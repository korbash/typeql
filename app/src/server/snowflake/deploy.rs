//! The deployment driver owns approval and FIFO order. Each of its storage
//! calls works at an observed writer revision. No repository operation runs
//! inside the database transaction or is retried by a CAS helper.
use super::{
    api::{self, Change},
    checks::Cut,
    Bridge, Build, Fenced, Record, Result, Server,
};
use crate::{
    connectors::snowflake::{publish::Release, reread::Slot},
    release::Opened,
    server::deploy::{
        snowflake::{self, Candidate, Driver, Layout, Queue, Spec, Storage, View},
        Proposal,
    },
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use typeql_protocol::{
    read_manifest::ReadManifest,
    refresh::{fingerprint, Definition, ReleaseRequest, ReleaseSnapshot, SchemaProfile},
};

const MOVED: &str = "stale: Snowflake deployment state changed";

pub(super) fn placement<'a>(layouts: &'a [Layout], request: &ReleaseRequest) -> Result<&'a Layout> {
    request.validate()?;
    Layout::validate_all(layouts)?;
    if request.compiler != typeql_core::ENGINE_HASH
        || request.dialect != SchemaProfile::Snowflake.as_str()
    {
        return Err("deploy: incompatible compiler or dialect".into());
    }
    let first = &layouts[0];
    if let Some(address) = request
        .ordinary
        .iter()
        .find(|a| !first.contains(&first.source, a))
    {
        return Err(format!(
            "deploy: ordinary binding {} outside the authorized Snowflake input schema",
            address.scan()
        ));
    }
    let layout = layouts
        .iter()
        .find(|schema| {
            request
                .targets
                .values()
                .all(|a| schema.contains(&schema.writer, a))
        })
        .ok_or("deploy: request does not fit one authorized Snowflake generation")?;
    layout.check_targets(request.targets.values())?;
    Ok(layout)
}

pub(super) fn for_release<'a>(
    layouts: &'a [Layout],
    request: &ReleaseRequest,
    release: &str,
) -> Result<&'a Layout> {
    let first = placement(layouts, request)?;
    if first.slot().is_none() {
        return Ok(first);
    }
    layouts
        .iter()
        .find(|layout| layout.slot() == Some(release))
        .ok_or_else(|| "deploy: release has no authorized table slot".into())
}

impl<B: Bridge> Server<B> {
    fn idle(&self, revision: u64) -> Result<Record> {
        let (actual, record) = self.initialized()?;
        if actual != revision || record.operation.is_some() {
            return Err(MOVED.into());
        }
        Ok(record)
    }

    fn frozen(&self, view: &View, candidate: &Candidate) -> Result<Record> {
        let record = self.idle(view.revision)?;
        if record.active.as_ref() != Some(&view.active)
            || record.queue != view.queue
            || record.queue.candidate() != Some(candidate)
            || view.active.manifest.release != candidate.predecessor
            || api::layout(&self.config, record.writer(&candidate.generation)?)?
                != &candidate.spec.layout
        {
            return Err(MOVED.into());
        }
        Ok(record)
    }

    /// Check every static proposal, including its inputs and check reads,
    /// before pinning a private generation or attempting an executor write.
    pub(super) fn spec(&self, model: &B::Model, build: &Build, release: &str) -> Result<Spec> {
        let spec = self.compile_spec(
            model,
            build,
            release,
            super::authority::verify_projections(&self.config, release),
        )?;
        super::authority::authorize(
            &self.config,
            &spec.layout,
            &spec.manifest,
            &spec.definitions,
        )?;
        Ok(spec)
    }

    /// The owner's offline plan stops before reading any attestation or opening a connection.
    #[cfg(test)]
    pub(super) fn planned_spec(
        &self,
        model: &B::Model,
        build: &Build,
        release: &str,
    ) -> Result<Spec> {
        self.compile_spec(model, build, release, |_| Ok(()))
    }

    pub(super) fn compile_spec(
        &self,
        model: &B::Model,
        build: &Build,
        release: &str,
        mut observe: impl FnMut(&typeql_protocol::refresh::RefreshPlan) -> Result<()>,
    ) -> Result<Spec> {
        let request = self.request(model, build)?;
        let schema = for_release(
            self.config.snowflake.as_deref().unwrap_or_default(),
            &request,
            release,
        )?;
        let manifest = self.bridge.manifest(model, build, release, &request)?;
        let mut definitions = BTreeMap::new();
        for (target, address) in &request.targets {
            let plan = self.bridge.proposal(model, target)?;
            api::validate(&self.config, schema, &plan)?;
            if plan.definition.target != *target
                || plan.definition.address != *address
                || plan.request.discovery.is_some()
                || plan.request.reset
            {
                return Err("deploy: static target differs from the saved model".into());
            }
            observe(&plan)?;
            definitions.insert(target.clone(), plan.definition);
        }
        Ok(Spec {
            layout: schema.clone(),
            request,
            manifest,
            definitions,
        })
    }

    fn resolve_candidate(&self, candidate: &Candidate) -> Result<B::Model> {
        let build = &candidate.proposal.merge;
        let model = self.bridge.model(build)?;
        if self.spec(&model, build, &candidate.spec.manifest.release)? != candidate.spec {
            return Err(MOVED.into());
        }
        Ok(model)
    }

    pub(in crate::server) fn pending_release(
        &self,
    ) -> Result<Option<crate::server::deploy::Report>> {
        if self
            .config
            .snowflake
            .iter()
            .flatten()
            .next()
            .and_then(Layout::slot)
            .is_none()
        {
            return Err("deploy: managed Snowflake releases require production slots".into());
        }
        Ok(self.initialized()?.1.queue.current().cloned())
    }

    pub(in crate::server) fn stage_target(
        &self,
        target: &crate::server::deploy::Target<'_>,
    ) -> Result<()> {
        let _guard = self.lock()?;
        let (_, record) = self.reconcile()?;
        let repository = snowflake::adapter(&self.config)?;
        let driver = Driver {
            storage: self,
            repository: &repository,
        };
        if self.config.github.is_some() {
            crate::server::deploy::github::queue_stage(
                &self.config,
                target,
                record.queue.current(),
                |report| driver.enqueue_report(report),
            )?;
            return driver.stage_front(target);
        }
        driver.stage_target(target)
    }

    pub(in crate::server) fn activate_target(&self, head: &str, sdk: &str) -> Result<()> {
        let _guard = self.lock()?;
        let record = self.ready()?;
        // Bootstrap can accept the first batch before --open-first.
        if record.current().is_none_or(|b| b.sdk != sdk) {
            return Err("deploy: pinned Snowflake build differs from pod SDK".into());
        }
        if record.active.is_none() {
            return Ok(());
        }
        let repository = snowflake::adapter(&self.config)?;
        Driver {
            storage: self,
            repository: &repository,
        }
        .acknowledge(head, sdk)
    }

    /// Operator interface only. Reader and loader HTTP never select a PR.
    pub(crate) fn deploy(&self, options: &[&str]) -> Result<Value> {
        let _guard = self.lock()?;
        let repository = snowflake::adapter(&self.config)?;
        let driver = Driver {
            storage: self,
            repository: &repository,
        };
        match options {
            ["--enqueue-pr", number] => {
                let number = number
                    .parse::<u64>()
                    .map_err(|_| "deploy: expected a PR number")?;
                Ok(json!({"ticket":driver.enqueue(number)?}))
            }
            ["--pr-status", ticket] => {
                let ticket = ticket
                    .parse::<i64>()
                    .map_err(|_| "deploy: expected a ticket")?;
                Ok(json!(driver.report(ticket)?))
            }
            ["--deploy-once"] => {
                self.reconcile()?;
                Ok(json!(driver.step()?))
            }
            _ => Err("deploy: invalid operator command".into()),
        }
    }
}

impl<B: Bridge> Server<B> {
    /// A new slot decodes the accepted deliveries again. The meaning of an
    /// accepted (key, revision) never changes, so compare both readings
    /// before the slot can open. One compiler reads one definition in one way.
    /// The writer is paused and accepted rows are immutable, so the result
    /// holds until the switch.
    pub(super) fn keep_accepted(
        &self,
        record: &Record,
        generation: &str,
        manifest: &ReadManifest,
        snapshot: &ReleaseSnapshot,
    ) -> Result<()> {
        let active = record.active.as_ref().ok_or(MOVED)?;
        // A reused generation keeps the same tables, nothing is read again.
        if active.generation == generation {
            return Ok(());
        }
        let runs = |generation: &str| -> Result<Option<&str>> {
            let layout = api::layout(&self.config, record.writer(generation)?)?;
            Ok(layout.runs_schema.as_deref())
        };
        let old_runs = runs(&active.generation)?;
        let new_runs = runs(generation)?;
        let mut changed = Vec::new();
        for prior in &active.snapshot.heads {
            let old = &prior.definition;
            if old.history.is_none() {
                continue;
            }
            let next = snapshot
                .heads
                .iter()
                .find(|h| h.definition.target == old.target)
                .ok_or(MOVED)?;
            let new = &next.definition;
            let kept = Definition { address: old.address.clone(), ..new.clone() } == *old;
            if !kept || active.manifest.sdk != manifest.sdk {
                changed.push((old, next));
            }
        }
        if changed.is_empty() {
            return Ok(());
        }
        // The open slot has accepted deliveries since its own release.
        let names = changed.iter().map(|(old, _)| old.target.as_str()).collect::<Vec<_>>();
        let heads = self.bridge.ingest_heads(old_runs, &names)?;
        for (old, next) in changed {
            let mut current = heads.iter().filter(|h| h.definition == *old);
            let (Some(head), None) = (current.next(), current.next()) else {
                return Err(MOVED.into());
            };
            let ([before], [after]) = (head.positions.as_slice(), next.positions.as_slice()) else {
                return Err("deploy: missing applied source position".into());
            };
            if before.address != after.address
                || before.generation != after.generation
                || before.version > after.version
            {
                return Err("stale: candidate has not applied the accepted prefix".into());
            }
            let slot = |runs, definition| Slot { runs, definition };
            let differences = self.bridge.reread(
                slot(old_runs, old),
                slot(new_runs, &next.definition),
                before.version,
            )?;
            if !differences.is_empty() {
                let found = differences
                    .iter()
                    .map(|d| format!("{} ({} from batch {})", d.kind, d.states, d.batch))
                    .collect::<Vec<_>>()
                    .join("; ");
                return Err(format!(
                    "deploy: {}: the changed history definition gives accepted revisions \
                     another meaning: {found}",
                    old.target
                ));
            }
        }
        Ok(())
    }
}

impl<B: Bridge> Storage for Server<B> {
    fn load(&self) -> Result<View> {
        let (revision, record) = self.initialized()?;
        if record.operation.is_some() {
            return Err(MOVED.into());
        }
        let layout = api::layout(&self.config, record.writer(&record.generation)?)?.clone();
        let active = record.active.ok_or("deploy: no open release")?;
        let inputs = self.bridge.upper_bounds(revision)?;
        if !inputs.keys().eq(record.inputs.keys()) {
            return Err("deploy: input registry differs from the open release".into());
        }
        Ok(View {
            revision,
            active,
            layout,
            queue: record.queue,
            inputs,
        })
    }

    fn save(&self, revision: u64, next: &Queue) -> Result<()> {
        let mut record = self.idle(revision)?;
        let current = record.active.as_ref().ok_or(MOVED)?;
        let old = record
            .queue
            .candidate()
            .filter(|c| !c.reused && c.generation != current.generation);
        let new = next
            .candidate()
            .filter(|c| !c.reused && c.generation != current.generation);
        let reserved;
        let change = match (old, new) {
            (None, Some(candidate)) => {
                if candidate.predecessor != current.manifest.release {
                    return Err(MOVED.into());
                }
                reserved = api::slot(&candidate.spec.layout, &candidate.generation);
                record.used.push(reserved.clone());
                let reuse = if candidate.spec.layout.slot().is_some() {
                    super::authority::reusable_histories(
                        &self.config,
                        &current.manifest,
                        &candidate.spec.manifest,
                    )?
                } else {
                    vec![]
                };
                Change::Pin(&reserved, reuse)
            }
            (Some(candidate), None) => {
                reserved = record.writer(&candidate.generation)?.clone();
                Change::Abandon(&reserved)
            }
            _ if old == new => Change::Save,
            (Some(old), Some(new)) if old.with_commit(&new.proposal.merge.commit) == *new => {
                Change::Save
            }
            _ => return Err(MOVED.into()),
        };
        record.queue = next.clone();
        if !self.commit(revision, &record, change)? {
            return Err(MOVED.into());
        }
        Ok(())
    }

    fn release_id(&self, view: &View) -> Result<String> {
        if view.layout.slot().is_none() {
            return Ok(uuid::Uuid::new_v4().simple().to_string());
        }
        let record = self.idle(view.revision)?;
        self.config
            .snowflake
            .iter()
            .flatten()
            .filter_map(Layout::slot)
            .find(|id| !record.used.iter().any(|g| g.generation == *id))
            .map(str::to_owned)
            .ok_or_else(|| "deploy: no unused owner-provisioned Snowflake slot".into())
    }

    fn plan(&self, view: &View, proposal: &Proposal, release: &str) -> Result<Spec> {
        if self.idle(view.revision)?.active.as_ref() != Some(&view.active)
            || proposal.base != view.active.build
        {
            return Err(MOVED.into());
        }
        let model = self.bridge.model(&proposal.merge)?;
        self.spec(&model, &proposal.merge, release)
    }

    fn stage(&self, candidate: &Candidate) -> Result<()> {
        let view = Storage::load(self)?;
        self.frozen(&view, candidate)?;
        let model = self.resolve_candidate(candidate)?;
        // A report-only merge must not write under the unmerged tree. Catch
        // up the active definitions using their existing trusted build.
        let (model, build) = if candidate.reused {
            (self.bridge.model(&view.active.build)?, &view.active.build)
        } else {
            (model, &candidate.proposal.merge)
        };
        let request = self.request(&model, build)?;
        let writer = Fenced {
            server: self,
            build,
            generation: &candidate.generation,
            bootstrap: false,
            layout: &candidate.spec.layout,
            predecessor: Some(&candidate.predecessor),
            candidate: Some(candidate),
        };
        for task in self
            .bridge
            .refresh(&model, build, &request, &writer, true, None)?
        {
            if let Some(error) = task.error {
                return Err(format!("deploy: cannot prepare {}: {error}", task.target));
            }
        }
        Ok(())
    }

    fn verify(&self, view: &mut View, candidate: &Candidate) -> Result<Opened> {
        let record = self.frozen(view, candidate)?;
        let model = self.resolve_candidate(candidate)?;
        let build = &candidate.proposal.merge;
        let spec = &candidate.spec;
        let snapshot = self
            .bridge
            .inspect(&spec.request, spec.layout.runs_schema.as_deref())?;
        // A new UUID is known to the owner only after pinning the proposal.
        // Leave that same proposal queued until its views are attested.
        api::attest(
            &self.config,
            record.writer(&candidate.generation)?,
            &spec.manifest,
            &snapshot,
        )
        .map_err(|_| "stale: candidate views await matching owner attestation")?;
        self.keep_accepted(&record, &candidate.generation, &spec.manifest, &snapshot)?;
        let cut = Cut {
            model: &model,
            build,
            generation: &candidate.generation,
            request: &spec.request,
            snapshot: &snapshot,
            candidate: true,
        };
        let check = self.measure_cut(&mut view.revision, record, cut)?;
        Ok(Opened {
            build: build.clone(),
            generation: candidate.generation.clone(),
            manifest: spec.manifest.clone(),
            slice_id: fingerprint(&snapshot),
            snapshot,
            run_id: check.accepted()?,
        })
    }

    fn expect(&self, view: &View, candidate: &Candidate, opened: &Opened) -> Result<()> {
        let record = self.frozen(view, candidate)?;
        let model = self.resolve_candidate(candidate)?;
        let spec = &candidate.spec;
        if candidate.proposal.merge != opened.build
            || candidate.generation != opened.generation
            || opened.manifest != spec.manifest
            || opened.slice_id != fingerprint(&opened.snapshot)
            || self
                .bridge
                .release(&model, &opened.build, Some(opened.snapshot.clone()))?
                != spec.request
            || self
                .bridge
                .inspect(&spec.request, spec.layout.runs_schema.as_deref())?
                != opened.snapshot
        {
            return Err(MOVED.into());
        }
        api::attest(
            &self.config,
            record.writer(&candidate.generation)?,
            &opened.manifest,
            &opened.snapshot,
        )?;
        self.confirm_check(&record, opened)?;
        self.frozen(view, candidate)?;
        Ok(())
    }

    fn open(
        &self,
        view: &View,
        candidate: &Candidate,
        opened: &Opened,
        next: &Queue,
    ) -> Result<()> {
        Storage::expect(self, view, candidate, opened)?;
        let mut record = self.frozen(view, candidate)?;
        let inputs = self.inputs(&opened.build, Some(&opened.manifest.release))?;
        record.bind(&inputs)?;
        if record.generation != opened.generation {
            record.predecessors.push(record.generation.clone());
            record.generation = opened.generation.clone();
        }
        record.retain_owner(&self.config)?;
        record.active = Some(opened.clone());
        record.queue = next.clone();
        record.opening = record.candidate_check.take();
        record.checks = record.opening.clone();
        record.tasks.clear();
        let release = Release {
            expected: Some(&view.active.manifest),
            manifest: &opened.manifest,
            generation: &opened.generation,
        };
        if self.bridge.main()? != opened.build
            || !self.commit(
                view.revision,
                &record,
                Change::Open(release, &opened.snapshot),
            )?
        {
            return Err(MOVED.into());
        }
        Ok(())
    }
}
