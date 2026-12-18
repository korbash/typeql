//! The deployment driver owns approval and FIFO order. Each of its storage
//! calls works at an observed writer revision. No repository operation runs
//! inside the database transaction or is retried by a CAS helper.
use super::{
    api::{self, Change},
    checks::Cut,
    Bridge, Build, Fenced, Record, Result, Server,
};
use crate::{
    connectors::snowflake::publish::Release,
    release::Opened,
    server::deploy::{
        snowflake::{self, Candidate, Driver, Layout, Queue, Spec, Storage, View},
        Proposal,
    },
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use typeql_protocol::refresh::{fingerprint, ReleaseRequest, SchemaProfile};

const MOVED: &str = "stale: Snowflake deployment state changed";

pub(super) fn placement<'a>(layouts: &'a [Layout], request: &ReleaseRequest) -> Result<&'a Layout> {
    request.validate()?;
    Layout::validate_all(layouts)?;
    if request.compiler != typeql_core::ENGINE_HASH
        || request.dialect != SchemaProfile::Snowflake.as_str()
    {
        return Err("deploy: incompatible compiler or dialect".into());
    }
    let layout = layouts
        .iter()
        .find(|schema| {
            request
                .targets
                .values()
                .all(|a| schema.contains(&schema.writer, a))
                && request
                    .ordinary
                    .iter()
                    .all(|a| schema.contains(&schema.source, a))
        })
        .ok_or("deploy: request does not fit one authorized Snowflake generation")?;
    layout.check_targets(request.targets.values())?;
    Ok(layout)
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
        let request = self.request(model, build)?;
        let schema = placement(
            self.config.snowflake.as_deref().unwrap_or_default(),
            &request,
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
                Change::Pin(&reserved)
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
            || !self.commit(view.revision, &record, Change::Open(release))?
        {
            return Err(MOVED.into());
        }
        Ok(())
    }
}
