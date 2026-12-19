//! The server and the writer share one serialized Snowflake transaction.
//! The journal is just one field of it. A transition is confirmed only by
//! reading all of its effects back, including what the read role will see.
pub(super) use super::authority::{attest, layout, slot};
use super::{scheduler, Build, Config, Live, Operation, Record, Result, Server, Service, RETRIES};
use crate::{
    connectors::snowflake::{
        self,
        publish::{self, Fence, Generation, Input, Release, Status},
    },
    server::deploy::snowflake::Layout,
};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::{
    fingerprint, Action, AdapterRequest, AdapterResponse, Address, Discovery, RecoveryRequest,
    RefreshPlan, RefreshReceipt, ReleaseRequest, ReleaseSnapshot, SchemaProfile, HISTORY_VERSION,
};

const MISMATCH: &str = "server: inconsistent Snowflake writer, journal or active release";
const CHANGED: &str = "stale: Snowflake writer changed before confirmation";

pub(crate) struct Bindings {
    pub revision: u64,
    pub build: Build,
    pub release: Option<String>,
    pub inputs: BTreeMap<String, Input>,
    /// The opened release already names each source's history target, even
    /// when a legacy loader binding predates Input::target.
    pub targets: BTreeMap<String, String>,
}

/// Reuse the publisher's exact committed cut. Run the same validation as
/// startup, including the owner's attestation and the active reader route.
pub(crate) fn confirmed_bindings(
    config: &Config,
    revision: u64,
    status: &Status,
) -> Result<Bindings> {
    let record = Service::new(config)?.confirm(revision, status)?;
    // Replays bypass planning. New deliveries use this exact revision
    // again when committing, so a concurrent pause invalidates a plan.
    if record.queue.paused() {
        return Err("server: publication paused for deployment".into());
    }
    let mut targets = BTreeMap::new();
    if let Some(active) = &record.active {
        for head in &active.snapshot.heads {
            let definition = &head.definition;
            if let Some(input) = definition
                .input
                .as_ref()
                .filter(|_| definition.history.is_some())
            {
                if targets
                    .insert(input.scan(), definition.target.clone())
                    .is_some()
                {
                    return Err("server: ambiguous source in the opened release".into());
                }
            }
        }
    }
    Ok(Bindings {
        revision,
        build: super::serving_build(&record)?.clone(),
        release: record.active.map(|a| a.manifest.release),
        inputs: record.inputs,
        targets,
    })
}

pub(crate) enum Change<'a> {
    Pin(&'a Generation, Vec<String>),
    Abandon(&'a Generation),
    Save,
    Inputs,
    Check(&'a str, &'a str),
    Grant(&'a Fence),
    End(&'a Fence, &'a RefreshPlan, Option<&'a RefreshReceipt>),
    Open(Release<'a>, &'a ReleaseSnapshot),
}

/// A response lost after COMMIT can be proved by readback. A conflicting
/// positive response never authorizes a transition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Reply {
    Applied,
    Conflict,
}

pub(crate) trait Store: Send + Sync {
    fn ingest_heads(&self, runs: Option<&str>, targets: &[&str]) -> Result<Vec<RefreshReceipt>>;
    fn status(&self) -> Result<(u64, Option<Status>)>;
    fn check_record(&self, id: &str) -> Result<Option<String>>;
    fn upper_bounds(&self, revision: u64) -> Result<BTreeMap<String, u64>>;
    fn apply(&self, revision: u64, next: &Status, change: Change<'_>) -> Result<Reply>;
    fn execute(&self, fence: &Fence, plan: &RefreshPlan) -> Result<RefreshReceipt>;
    fn read(&self, request: AdapterRequest, runs_schema: Option<&str>) -> Result<AdapterResponse>;

    fn discover(&self, plan: &RefreshPlan, runs: Option<&str>) -> Result<Option<Discovery>> {
        match self.read(AdapterRequest::Discover(plan.clone()), runs)? {
            AdapterResponse::Discovered(cut) => {
                plan.accept_discovery(&cut)?;
                Ok(Some(cut))
            }
            AdapterResponse::Unavailable {
                plan_id,
                scope,
                reason,
            } => {
                plan.accept_unavailable(&plan_id, &scope, reason)?;
                Ok(None)
            }
            AdapterResponse::Error(message) => Err(message),
            _ => Err("server: expected a Snowflake discovery".into()),
        }
    }

    fn inspect(&self, request: &ReleaseRequest, runs: Option<&str>) -> Result<ReleaseSnapshot> {
        match self.read(AdapterRequest::InspectRelease(request.clone()), runs)? {
            AdapterResponse::Release(snapshot) => {
                request.accept(&snapshot)?;
                Ok(snapshot)
            }
            AdapterResponse::Error(message) => Err(message),
            _ => Err("server: expected a Snowflake release snapshot".into()),
        }
    }

    fn archived(&self, fence: &Fence, plan: &RefreshPlan) -> Result<Option<RefreshReceipt>> {
        let request = RecoveryRequest {
            version: HISTORY_VERSION,
            scope: plan.request.scope.clone().ok_or(MISMATCH)?,
            plan_id: fence.operation.plan_id.clone(),
            target: plan.request.target.clone(),
            dialect: plan.request.dialect.clone(),
        };
        let runs = fence.operation.runs_schema.as_deref();
        match self.read(AdapterRequest::Recover(request.clone()), runs)? {
            AdapterResponse::Recovered {
                plan: saved,
                receipt,
            } if *saved == *plan => {
                request.accept(&saved, &receipt)?;
                Ok(Some(receipt))
            }
            // Absence here is only a proposal to revoke. End must prove
            // absence again in the journal transaction.
            AdapterResponse::Error(message) if message == snowflake::NO_COMMITTED_RUN => Ok(None),
            AdapterResponse::Error(message) => Err(message),
            _ => Err("server: the archive did not return this exact sealed plan".into()),
        }
    }
}

impl Store for Live {
    fn ingest_heads(&self, runs: Option<&str>, targets: &[&str]) -> Result<Vec<RefreshReceipt>> {
        snowflake::ingest_heads(&self.config.scope, runs, targets)
    }

    fn status(&self) -> Result<(u64, Option<Status>)> {
        publish::status(&self.config.scope, &self.config.project)
    }

    fn check_record(&self, id: &str) -> Result<Option<String>> {
        publish::check_record(&self.config.scope, &self.config.project, id)
    }
    fn upper_bounds(&self, revision: u64) -> Result<BTreeMap<String, u64>> {
        publish::upper_bounds(&self.config.scope, &self.config.project, revision)
    }

    fn apply(&self, revision: u64, next: &Status, change: Change<'_>) -> Result<Reply> {
        let scope = &self.config.scope;
        let project = &self.config.project;
        let body = &next.journal;
        let inputs = || next.inputs.values().cloned().collect::<Vec<_>>();
        match change {
            Change::Pin(slot, reuse) => {
                publish::pin_candidate(scope, project, revision, body, slot, &reuse)?
            }
            Change::Abandon(slot) => {
                super::routing::require_complete(
                    &self.config,
                    next.active.as_ref().map(|m| m.release.as_str()),
                    &slot.generation,
                    true,
                )?;
                publish::abandon_candidate(scope, project, revision, body, slot)?
            }
            Change::Check(id, archive) => {
                publish::save_check(scope, project, revision, body, id, archive)?
            }
            Change::Save => publish::save(scope, project, revision, body)?,
            Change::Inputs => publish::save_with_inputs(scope, project, revision, body, &inputs())?,
            Change::Grant(fence) => {
                let actual =
                    publish::begin_refresh(scope, project, revision, body, &fence.operation)?;
                if actual != *fence {
                    return Ok(Reply::Conflict);
                }
            }
            Change::End(fence, plan, expected) => {
                let actual = publish::end_refresh(scope, project, revision, body, fence, plan)?;
                if actual.as_ref() != expected {
                    return Ok(Reply::Conflict);
                }
            }
            Change::Open(release, snapshot) => {
                super::routing::require_complete(
                    &self.config,
                    release.expected.map(|m| m.release.as_str()),
                    release.generation,
                    false,
                )?;
                publish::open_verified(
                    scope,
                    project,
                    revision,
                    body,
                    &inputs(),
                    &release,
                    snapshot,
                )?
            }
        }
        Ok(Reply::Applied)
    }

    fn execute(&self, fence: &Fence, plan: &RefreshPlan) -> Result<RefreshReceipt> {
        let checks = if !plan.definition.view && plan.definition.input.is_none() {
            super::authority::downstream_checks(
                &self.config,
                Some(&fence.operation.generation),
                &plan.definition.address,
            )?
        } else {
            vec![]
        };
        publish::refresh(
            &self.config.scope,
            &self.config.project,
            fence,
            plan,
            checks,
        )
        .map_err(|error| error.to_string())
    }

    fn read(&self, request: AdapterRequest, runs: Option<&str>) -> Result<AdapterResponse> {
        snowflake::respond_for_generation(request, runs).map_err(str::to_owned)
    }
}

/// The grant identifies one build, writer generation and operation.
impl Record {
    pub(super) fn writer(&self, generation: &str) -> Result<&Generation> {
        self.used
            .iter()
            .find(|g| g.generation == generation)
            .ok_or_else(|| MISMATCH.into())
    }

    fn authorized(&self, build: &Build, generation: &str) -> bool {
        if generation == self.generation {
            return self.current() == Some(build);
        }
        self.queue.candidate().is_some_and(|c| {
            !c.reused
                && c.generation == generation
                && c.proposal.merge == *build
                && self
                    .active
                    .as_ref()
                    .is_some_and(|a| a.manifest.release == c.predecessor)
        })
    }

    fn grant(&self, op: &Operation) -> Result<Fence> {
        if !self.authorized(&op.build, &op.generation) {
            return Err(MISMATCH.into());
        }
        let writer = self.writer(&op.generation)?;
        Ok(Fence {
            revision: op.revision,
            operation: publish::Operation {
                id: op.attempt.clone(),
                generation: op.generation.clone(),
                plan_id: op.plan.plan_id.clone(),
                runs_schema: writer.runs_schema.clone(),
            },
        })
    }

    /// Independent projection of the durable journal into the physical
    /// control row. Compare every column of the state, even on a restart.
    fn projected(&self, config: &Config, revision: u64) -> Result<Status> {
        let writer = self.writer(&self.generation)?;
        let mut ids = BTreeSet::new();
        let mut schemas = BTreeSet::new();
        for used in &self.used {
            let schema = layout(config, used)?;
            if !ids.insert(&used.generation)
                || !schemas.insert(schema.slot().unwrap_or(&schema.writer))
            {
                return Err(MISMATCH.into());
            }
        }
        let current = self.active.as_ref().map(|_| writer.clone());
        let release = self.active.as_ref().map(|a| a.manifest.release.clone());
        let candidate = match &self.active {
            None if self.predecessors.is_empty() && self.owners.is_empty() => Some(writer.clone()),
            None => return Err(MISMATCH.into()),
            Some(opened) => {
                if opened.generation != self.generation
                    || opened.manifest.commit != opened.build.commit
                    || opened.slice_id != fingerprint(&opened.snapshot)
                    || opened.run_id.trim().is_empty()
                {
                    return Err(MISMATCH.into());
                }
                self.confirm_owners(config)?;
                self.queue
                    .candidate()
                    .filter(|c| !c.reused && c.generation != writer.generation)
                    .map(|c| self.writer(&c.generation).cloned())
                    .transpose()?
            }
        };
        let schema = layout(config, writer)?;
        for (key, input) in &self.inputs {
            let build = self.current().ok_or(MISMATCH)?;
            if key != &input.address.scan()
                || input.bootstrap != release.is_none()
                || input.contract != *release.as_ref().unwrap_or(&build.build_id)
                || input.generation != fingerprint(&input.address)
                || !schema.contains(&schema.source, &input.address)
                || input.plan_id.len() != 64
                || !input.plan_id.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(MISMATCH.into());
            }
        }
        let fence = self
            .operation
            .as_ref()
            .map(|op| {
                if op.revision != revision {
                    return Err(MISMATCH.into());
                }
                validate(
                    config,
                    layout(config, self.writer(&op.generation)?)?,
                    &op.plan,
                )?;
                self.grant(op)
            })
            .transpose()?;
        Ok(Status {
            revision,
            journal: self.encode()?,
            generation: Some(writer.generation.clone()),
            runs_schema: writer.runs_schema.clone(),
            current,
            active: self.active.as_ref().map(|a| a.manifest.clone()),
            candidate,
            used: self.used.clone(),
            predecessors: self.predecessors.clone(),
            release,
            inputs: self.inputs.clone(),
            fence,
        })
    }

    pub(super) fn bind(&mut self, inputs: &[Input]) -> Result<()> {
        self.inputs = inputs
            .iter()
            .map(|i| (i.address.scan(), i.clone()))
            .collect();
        if self.inputs.len() != inputs.len() {
            return Err("server: ambiguous source contracts".into());
        }
        Ok(())
    }
}

pub(super) fn validate(config: &Config, schema: &Layout, plan: &RefreshPlan) -> Result<()> {
    plan.validate()?;
    if typeql_protocol::read_manifest::stream_key(&plan.definition.address)
        && (!plan.definition.view
            || plan
                .definition
                .input
                .as_ref()
                .map(typeql_protocol::read_manifest::stream)
                .as_ref()
                != Some(&plan.definition.address))
    {
        return Err("server: invalid implicit history address".into());
    }
    if plan.definition.view {
        let slot = schema
            .slot()
            .ok_or("server: views require production slots")?;
        if let Some(cut) = &plan.request.discovery {
            let proof = super::authority::view_proof(config, Some(slot), plan)?;
            if let Some(registry) = &cut.history {
                proof.accepts(registry)?;
            }
        }
    }
    let read =
        |a: &Address| schema.contains(&schema.source, a) || schema.contains(&schema.writer, a);
    let managed = |d: &typeql_protocol::refresh::Definition| {
        schema.contains(&schema.writer, &d.address)
            && d.input
                .as_ref()
                .is_none_or(|a| schema.contains(&schema.source, a))
    };
    if plan.request.scope.as_ref() != Some(&config.scope)
        || plan.request.dialect != SchemaProfile::Snowflake.as_str()
        || plan.compiler != typeql_core::ENGINE_HASH
        || plan.action == Action::Reset
        || !managed(&plan.definition)
        || !plan.reads.iter().all(read)
        || !plan.check_reads.iter().all(|(a, _)| read(a))
        || !plan.read_equations.iter().all(|e| read(&e.address))
        || plan.request.discovery.as_ref().is_some_and(|cut| {
            cut.intervals.iter().any(|i| {
                !read(&i.to.address)
                    || i.ancestors.iter().any(|p| !read(&p.address))
                    || i.definition.as_ref().is_some_and(|d| !managed(d))
                    || i.publications.iter().any(|p| !managed(&p.definition))
            }) || cut.history.as_ref().is_some_and(|h| {
                h.formats
                    .values()
                    .any(|s| !schema.contains(&schema.source, &s.address))
            })
        })
    {
        return Err("server: plan is outside the authorized Snowflake writer generation".into());
    }
    Ok(())
}

fn advance(revision: u64) -> Result<u64> {
    revision
        .checked_add(1)
        .ok_or_else(|| "server: writer revision exhausted".into())
}

impl<B: Store> Server<B> {
    /// Status reads the active manifest and writer row under one revision.
    pub(super) fn load(&self) -> Result<(u64, Option<Record>)> {
        let (revision, row) = self.bridge.status()?;
        let Some(status) = row else {
            return Ok((revision, None));
        };
        Ok((revision, Some(self.confirm(revision, &status)?)))
    }

    fn confirm(&self, revision: u64, status: &Status) -> Result<Record> {
        let record = Record::parse(&status.journal, &self.context)?;
        if record.publish_queue && !self.config.snowflake_queue {
            return Err("server: this installation requires snowflake_queue".into());
        }
        if status.revision == 0
            || status.revision != revision
            || record.projected(&self.config, status.revision)? != *status
        {
            return Err(MISMATCH.into());
        }
        Ok(record)
    }

    pub(super) fn initialized(&self) -> Result<(u64, Record)> {
        let (revision, record) = self.load()?;
        Ok((
            revision,
            record.ok_or("server: no Snowflake journal, run --init")?,
        ))
    }

    /// Only a new body at this exact CAS revision proves that our write won.
    /// A concurrent writer may already have advanced the outer lock again.
    pub(super) fn commit(&self, revision: u64, next: &Record, change: Change<'_>) -> Result<bool> {
        let expected = next.projected(&self.config, advance(revision)?)?;
        let evidence = match &change {
            Change::Check(id, body) => Some((*id, *body)),
            _ => None,
        };
        let reply = self.bridge.apply(revision, &expected, change);
        if matches!(reply, Ok(Reply::Conflict)) {
            return Err(MISMATCH.into());
        }
        let (actual, status) = self.bridge.status()?;
        if actual < expected.revision || status.as_ref() != Some(&expected) {
            if actual == revision {
                reply?;
            }
            return Ok(false);
        }
        if let Some((id, body)) = evidence {
            if self.bridge.check_record(id)?.as_deref() != Some(body) {
                return Err("server: verification archive not confirmed".into());
            }
        }
        Ok(true)
    }

    pub fn initialize(&self) -> Result<serde_json::Value> {
        let _guard = self.lock()?;
        let (revision, record) = self.load()?;
        if record.is_some() {
            return Err("server: Snowflake is already initialized".into());
        }
        let mut next = Record::new(&self.context);
        next.publish_queue = self.config.snowflake_queue;
        let first = self
            .config
            .snowflake
            .as_ref()
            .and_then(|v| v.first())
            .ok_or(MISMATCH)?;
        if let Some(id) = first.slot() {
            next.generation = id.into();
        }
        let initial = slot(first, &next.generation);
        next.used.push(initial.clone());
        if !self.commit(revision, &next, Change::Pin(&initial, vec![]))? {
            return Err(CHANGED.into());
        }
        Ok(serde_json::json!({"initialized":true, "generation":next.generation}))
    }

    #[cfg(test)]
    pub(super) fn dispatch(
        &self,
        build: &Build,
        generation: &str,
        predecessor: Option<&str>,
        plan: &RefreshPlan,
    ) -> Result<Fence> {
        self.dispatch_for(build, generation, predecessor, plan, None)
    }

    pub(super) fn dispatch_for(
        &self,
        build: &Build,
        generation: &str,
        predecessor: Option<&str>,
        plan: &RefreshPlan,
        candidate: Option<&crate::server::deploy::snowflake::Candidate>,
    ) -> Result<Fence> {
        if !plan.action.executable() || plan.request.discovery.is_none() {
            return Err("server: expected a bound plan".into());
        }
        let (revision, mut record) = self.initialized()?;
        // A pass may have planned just before Preparing became durable.
        // Match the exact candidate even for a reused active generation.
        let admitted = match candidate {
            None => !record.queue.paused(),
            Some(c) => {
                record.queue.paused()
                    && record.queue.candidate() == Some(c)
                    && c.generation == generation
            }
        };
        if !admitted
            || record.operation.is_some()
            || !record.authorized(build, generation)
            || record.active.as_ref().map(|a| a.manifest.release.as_str()) != predecessor
        {
            return Err("stale: another Snowflake writer or build".into());
        }
        let operation = Operation::new(build, generation, advance(revision)?, plan);
        let fence = record.grant(&operation)?;
        record.operation = Some(operation);
        if !self.commit(revision, &record, Change::Grant(&fence))? {
            return Err(CHANGED.into());
        }
        Ok(fence)
    }

    /// Resolve exactly one grant. Never re-send Execute during recovery.
    /// End tests archive presence and revokes in one transaction.
    fn finish(&self, fence: &Fence, plan: &RefreshPlan) -> Result<Option<RefreshReceipt>> {
        for _ in 0..RETRIES {
            let (revision, mut record) = self.initialized()?;
            let saved = self.bridge.archived(fence, plan)?;
            let Some(op) = record
                .operation
                .take()
                .filter(|o| o.attempt == fence.operation.id)
            else {
                // A second controller may already have settled this grant.
                let known = match &saved {
                    None => &record.revoked,
                    Some(_) => &record.completed,
                };
                if known.as_ref().is_some_and(|o| {
                    o.attempt == fence.operation.id
                        && o.plan_id == plan.plan_id
                        && o.target == plan.definition.target
                        && saved.as_ref().is_none_or(|r| r.completed_at == o.at)
                }) {
                    return Ok(saved);
                }
                return Err(CHANGED.into());
            };
            if record.grant(&op)? != *fence || op.plan != *plan {
                return Err(MISMATCH.into());
            }
            match &saved {
                Some(r) => record.completed = Some(op.outcome(r.completed_at)),
                None => record.revoked = Some(op.outcome(scheduler::now()?)),
            }
            let end = Change::End(fence, plan, saved.as_ref());
            if self.commit(revision, &record, end)? {
                return Ok(saved);
            }
        }
        Err(CHANGED.into())
    }

    pub(super) fn reconcile(&self) -> Result<(u64, Record)> {
        let (revision, record) = self.initialized()?;
        if let Some(op) = &record.operation {
            let fence = record.grant(op)?;
            self.finish(&fence, &op.plan)?;
            return self.initialized();
        }
        Ok((revision, record))
    }

    pub(super) fn settle(
        &self,
        fence: &Fence,
        plan: &RefreshPlan,
        reply: Result<RefreshReceipt>,
    ) -> Result<RefreshReceipt> {
        let found = self.finish(fence, plan)?;
        match (reply, found) {
            (Ok(sent), Some(saved)) if sent == saved => Ok(saved),
            (Err(_), Some(saved)) => Ok(saved),
            (Err(message), None) => Err(message),
            _ => Err("server: Snowflake did not confirm the refresh receipt".into()),
        }
    }
}
