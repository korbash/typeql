//! The server derives plans and read manifests from the attested saved tree.
//! Only the control store may grant write access to one of these plans.
use super::{api::Store, deploy};
use crate::{
    connectors::snowflake::{
        data_tests,
        publish::Input,
        reread::{self, Difference, Slot},
    },
    model_builder::ModelBuilder,
    refresh::saved_plan,
    saved::{SavedReply, SavedRequest},
    server::{
        scheduler::{self, Task, Writer},
        Build, Config, ConsumerRepository, Result,
    },
};
use std::sync::Arc;
use typeql_core::statistics::{CompletedRun, HistoryInput, StatisticsManifest};
use typeql_protocol::{
    read_manifest::ReadManifest,
    refresh::{Address, RefreshPlan, RefreshRequest, ReleaseRequest, ReleaseSnapshot},
};

pub(crate) trait Bridge: Store {
    /// Saved model of one attested build, loaded for a single pass.
    type Model;

    fn proposal(&self, model: &Self::Model, target: &str) -> Result<RefreshPlan>;
    /// Attestation of the protected main.
    fn main(&self) -> Result<Build>;
    fn initial_build(&self) -> Result<Build> {
        self.main()
    }
    /// Verifies the export tree, SDK and saved build of the attestation.
    fn model(&self, build: &Build) -> Result<Self::Model>;
    fn release(
        &self,
        model: &Self::Model,
        build: &Build,
        snapshot: Option<ReleaseSnapshot>,
    ) -> Result<ReleaseRequest>;
    /// The scheduler's refresh pass, with every write through `writer`.
    fn refresh(
        &self,
        model: &Self::Model,
        build: &Build,
        request: &ReleaseRequest,
        writer: &dyn Writer,
        candidate: bool,
        explicit: Option<&str>,
    ) -> Result<Vec<Task>>;
    fn manifest(
        &self,
        model: &Self::Model,
        build: &Build,
        release: &str,
        request: &ReleaseRequest,
    ) -> Result<ReadManifest>;
    fn statistics(
        &self,
        model: &Self::Model,
        slice: &str,
        registries: Vec<HistoryInput>,
    ) -> Result<StatisticsManifest>;

    fn inputs(&self, build: &Build, release: Option<&str>) -> Result<Vec<Input>>;
    /// States that the new slot reads differently from the open one, up to
    /// the last delivery accepted by the open slot.
    fn reread(&self, old: Slot<'_>, new: Slot<'_>, last: u64) -> Result<Vec<Difference>>;
    fn history_inputs(
        &self,
        snapshot: &ReleaseSnapshot,
        revision: u64,
        runs: Option<&str>,
        request: &ReleaseRequest,
    ) -> Result<Option<Vec<HistoryInput>>>;
    fn data_tests(
        &self,
        manifest: &StatisticsManifest,
        revision: u64,
        snapshot: &ReleaseSnapshot,
        runs: Option<&str>,
        request: &ReleaseRequest,
    ) -> Result<CompletedRun>;
}

pub(crate) struct Live {
    pub(super) config: Config,
}

impl Bridge for Live {
    type Model = Arc<ModelBuilder>;

    fn proposal(&self, model: &Self::Model, target: &str) -> Result<RefreshPlan> {
        saved_plan(
            model,
            &RefreshRequest {
                target: target.into(),
                dialect: self.config.profile.as_str().into(),
                scope: Some(self.config.scope.clone()),
                discovery: None,
                full: false,
                reset: false,
            },
            false,
        )
    }

    fn main(&self) -> Result<Build> {
        self.config.repository.main()
    }

    fn initial_build(&self) -> Result<Build> {
        crate::server::deploy::github::bootstrap_build(&self.config)
    }
    fn model(&self, build: &Build) -> Result<Self::Model> {
        crate::release::model(&self.config, build)
    }

    fn release(
        &self,
        model: &Self::Model,
        build: &Build,
        snapshot: Option<ReleaseSnapshot>,
    ) -> Result<ReleaseRequest> {
        let request = crate::release::request(&self.config, model, snapshot)?;
        if request.build != build.build_id {
            return Err("stale: the saved build differs from the attestation".into());
        }
        Ok(request)
    }

    fn refresh(
        &self,
        model: &Self::Model,
        build: &Build,
        request: &ReleaseRequest,
        writer: &dyn Writer,
        candidate: bool,
        explicit: Option<&str>,
    ) -> Result<Vec<Task>> {
        let config = &self.config;
        scheduler::refresh_with(config, model, build, request, writer, candidate, explicit)
    }

    fn manifest(
        &self,
        model: &Self::Model,
        build: &Build,
        release: &str,
        request: &ReleaseRequest,
    ) -> Result<ReadManifest> {
        let layouts = self.config.snowflake.as_deref().unwrap_or_default();
        let layout = deploy::for_release(layouts, request, release)?;
        let database = &layout.database;
        let retained = super::routing::addresses(&self.config, layout, release)?;
        let locate = |address: &Address| {
            if !layout.contains(&layout.writer, address) {
                return Err(
                    "server: managed target leaves the selected Snowflake generation".into(),
                );
            }
            Ok(Address {
                database: if layout.slot().is_some() {
                    format!("{}.{}", layout.database, layout.reader)
                } else {
                    layout.reader.clone()
                },
                table: retained
                    .get(address)
                    .cloned()
                    .unwrap_or(layout.reader_table(&address.table)?),
            })
        };
        crate::release::read_manifest(
            &self.config,
            build,
            release,
            model,
            request,
            database,
            locate,
        )
    }

    fn statistics(
        &self,
        model: &Self::Model,
        slice: &str,
        registries: Vec<HistoryInput>,
    ) -> Result<StatisticsManifest> {
        let query = SavedRequest::StatisticsManifest {
            scope: self.config.scope.clone(),
            slice: Some(slice.to_owned()),
            registries,
        };
        let SavedReply::StatisticsManifest(manifest) = model.execute_saved(query, || false)? else {
            return Err("unexpected data-tests manifest reply".into());
        };
        Ok(*manifest)
    }

    fn inputs(&self, build: &Build, release: Option<&str>) -> Result<Vec<Input>> {
        crate::server::batches::snowflake_inputs(&self.config, build, release)
    }

    fn reread(&self, old: Slot<'_>, new: Slot<'_>, last: u64) -> Result<Vec<Difference>> {
        reread::reread(&self.config.scope, old, new, last)
    }

    fn history_inputs(
        &self,
        snapshot: &ReleaseSnapshot,
        revision: u64,
        runs: Option<&str>,
        request: &ReleaseRequest,
    ) -> Result<Option<Vec<HistoryInput>>> {
        data_tests::history_inputs(snapshot, revision, runs, request)
    }

    fn data_tests(
        &self,
        manifest: &StatisticsManifest,
        revision: u64,
        snapshot: &ReleaseSnapshot,
        runs: Option<&str>,
        request: &ReleaseRequest,
    ) -> Result<CompletedRun> {
        data_tests::execute(manifest, revision, snapshot, runs, request)
    }
}
