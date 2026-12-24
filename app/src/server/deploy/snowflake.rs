//! Snowflake deployment is part of the server journal. The consumer's merge
//! and the database commit are separate. A verified intent survives either
//! lost reply and keeps the same PR at the front until both are confirmed.
use super::{
    adapter, retry_preparation, Config, Intent, Phase, Plan, Proposal, PullRequests, Report,
    Result, Review,
};
use crate::release::Opened;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use typeql_protocol::{
    read_manifest::ReadManifest,
    refresh::{Definition, ReleaseRequest},
};

mod placement;
pub use placement::Layout;
#[cfg(test)]
pub(in crate::server) mod tests;

pub fn adapter(config: &Config) -> Result<impl PullRequests + '_> {
    adapter::Adapter::new(config)
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub layout: Layout,
    pub request: ReleaseRequest,
    pub manifest: ReadManifest,
    pub definitions: BTreeMap<String, Definition>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Candidate {
    pub proposal: Proposal,
    pub predecessor: String,
    pub generation: String,
    pub reused: bool,
    pub spec: Spec,
}

/// One consistent read, including the actual reader pointer, writer,
/// installation and published upper bounds keyed by input address.scan().
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct View {
    pub revision: u64,
    pub active: Opened,
    pub layout: Layout,
    pub queue: Queue,
    pub inputs: BTreeMap<String, u64>,
}

/// The controller implements every write with a conditional journal transition.
/// No transition can overtake an unsettled executor operation. Read errors
/// are indeterminate. A changed cut or concurrent writer returns "stale:".
pub trait Storage {
    fn load(&self) -> Result<View>;
    /// Pin or abandon a private candidate with the journal transition.
    fn save(&self, revision: u64, next: &Queue) -> Result<()>;
    fn release_id(&self, _view: &View) -> Result<String> {
        Ok(uuid::Uuid::new_v4().simple().to_string())
    }
    /// Static checks on the immutable tree and the owner's configured slot.
    fn plan(&self, view: &View, proposal: &Proposal, release: &str) -> Result<Spec>;
    /// Repeatable. Only fenced candidate writes in its private generation.
    /// For reuse only the active writer may catch up its own definitions.
    fn stage(&self, candidate: &Candidate) -> Result<()>;
    /// Complete checks and --expect against this exact view. Never return
    /// an Opened on missing evidence, violations, or a stale measurement.
    /// If this saves the check itself, advance only view.revision by the
    /// one confirmed CAS, including when a check rejected the candidate.
    fn verify(&self, view: &mut View, candidate: &Candidate) -> Result<Opened>;
    /// Re-attest the saved tree, addresses and --expect cut at view.revision.
    fn expect(&self, view: &View, candidate: &Candidate, opened: &Opened) -> Result<()>;
    /// Atomically install the inputs, writer, manifest and journal against
    /// the predecessor and view.revision. Preserve all earlier addresses.
    fn open(&self, view: &View, candidate: &Candidate, opened: &Opened, next: &Queue)
        -> Result<()>;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    candidate: Candidate,
    project_run: String,
    verified: Option<Opened>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Queue {
    reports: Vec<Report>,
    sequence: i64,
    outbox: VecDeque<(i64, Report)>,
    pending: Option<Pending>,
    // Retain every reservation, even when a proposal was withdrawn after
    // partial writes. No future approval may inherit that archive.
    reserved: BTreeSet<String>,
}

impl Queue {
    pub(in crate::server) fn paused(&self) -> bool {
        self.front()
            .is_some_and(|index| self.reports[index].pauses_increments())
    }

    pub fn candidate(&self) -> Option<&Candidate> {
        self.pending.as_ref().map(|p| &p.candidate)
    }

    pub(in crate::server) fn current(&self) -> Option<&Report> {
        self.front().map(|i| &self.reports[i])
    }

    fn front(&self) -> Option<usize> {
        self.reports.iter().position(|item| !item.terminal())
    }

    fn record(&mut self, index: usize, report: Report) -> Result<()> {
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or("deploy: event overflow")?;
        self.outbox.push_back((self.sequence, report.clone()));
        if index == self.reports.len() {
            self.reports.push(report);
        } else {
            if report.terminal() || report.phase == Phase::Queued {
                self.pending = None;
            }
            self.reports[index] = report;
        }
        Ok(())
    }
}

pub struct Driver<'a, S, R> {
    pub storage: &'a S,
    pub repository: &'a R,
}

impl<S: Storage, R: PullRequests> Driver<'_, S, R> {
    fn approved(&self, number: u64) -> Result<Option<Proposal>> {
        let Some(p) = self.repository.approved(number)? else {
            return Ok(None);
        };
        p.base.validate()?;
        p.merge.validate()?;
        if number == 0
            || p.number != number
            || p.head.trim().is_empty()
            || p.base.commit == p.merge.commit
        {
            return Err("deploy: invalid prepared merge".into());
        }
        Ok(Some(p))
    }

    pub fn enqueue(&self, number: u64) -> Result<i64> {
        if self.approved(number)?.is_none() {
            return Err("deploy: expected an approved pull request".into());
        }
        self.enqueue_report(Report::queued(number))
    }

    pub(in crate::server) fn enqueue_report(&self, report: Report) -> Result<i64> {
        let view = self.storage.load()?;
        let mut next = view.queue;
        if report.stage.is_some() && next.current().is_some() {
            return Err("deploy: another release already queued".into());
        }
        if let Some(i) = next
            .reports
            .iter()
            .position(|r| r.number == report.number && !r.terminal())
        {
            return Ok(i as i64 + 1);
        }
        next.record(next.reports.len(), report)?;
        self.storage.save(view.revision, &next)?;
        Ok(next.reports.len() as i64)
    }

    pub fn report(&self, ticket: i64) -> Result<Report> {
        let view = self.storage.load()?;
        usize::try_from(ticket)
            .ok()
            .and_then(|n| n.checked_sub(1))
            .and_then(|i| view.queue.reports.get(i))
            .cloned()
            .ok_or_else(|| "deploy: unknown ticket".into())
    }

    // Only acknowledge the exact events delivered. A lost ack may replay
    // events with the same IDs, including the terminal event after a crash.
    fn deliver(&self) -> Result<View> {
        let mut view = self.storage.load()?;
        if !view.queue.outbox.is_empty() {
            for (event, report) in view.queue.outbox.drain(..) {
                self.repository.publish(event, &report)?;
            }
            self.storage.save(view.revision, &view.queue)?;
            view = self.storage.load()?;
        }
        Ok(view)
    }

    pub fn step(&self) -> Result<Option<Report>> {
        self.step_for(None)
    }

    fn step_for(&self, target: Option<&super::helm::Target<'_>>) -> Result<Option<Report>> {
        let mut view = self.deliver()?;
        let Some(i) = view.queue.front() else {
            return Ok(None);
        };
        let mut report = view.queue.reports[i].clone();
        if let Some(target) = target {
            target.check(&report)?;
        }
        report.diagnostic = None;
        let mut next = view.queue.clone();
        if let Err(error) = self.advance(&mut view, &mut next, &mut report, target) {
            // An indeterminate repository or database outcome is never a
            // rejection. CAS also protects against a committed, lost reply.
            next = view.queue.clone();
            report = next.reports[i].clone();
            report.diagnostic = Some(error);
        }
        // A successful open advanced the revision. Do not try to clear
        // an earlier diagnostic by writing through the pre-open fence.
        if report.phase == Phase::Verified
            && view.queue.reports[i].phase == Phase::Verified
            && report.proposal == view.queue.reports[i].proposal
            && report.diagnostic.is_none()
        {
            return Ok(Some(report));
        }
        if view.queue.reports[i] != report {
            next.record(i, report.clone())?;
            self.storage.save(view.revision, &next)?;
            self.deliver()?;
        }
        Ok(Some(report))
    }

    // A successful Job leaves Verified durable. Only the serving pod may
    // retire this intent after proving its local SDK, export and PR identity.
    fn opened(&self, view: &View, report: &Report) -> Result<bool> {
        if report.phase != Phase::Verified {
            return Ok(false);
        }
        let intent = report
            .intent
            .as_ref()
            .ok_or("deploy: missing verified intent")?;
        if intent.release != view.active.manifest.release {
            return Ok(false);
        }
        let proposal = report
            .proposal
            .as_ref()
            .ok_or("deploy: missing verified proposal")?;
        let pending = view
            .queue
            .pending
            .as_ref()
            .ok_or("deploy: missing opened candidate")?;
        if pending.verified.as_ref() != Some(&view.active)
            || pending.candidate.proposal != *proposal
            || pending.candidate.spec.layout != view.layout
            || &pending.intent(&view.active, &intent.inputs) != intent
            || self.repository.review(proposal)? != Review::Merged
            || self.repository.main()? != proposal.merge
        {
            return Err("deploy: unconfirmed Snowflake handoff".into());
        }
        pending.candidate.confirm(&intent.inputs, &view.active)?;
        Ok(true)
    }

    pub(in crate::server) fn stage_target(&self, target: &super::helm::Target<'_>) -> Result<()> {
        if self.storage.load()?.queue.current().is_none() {
            self.enqueue(target.number)?;
        }
        self.stage_front(target)
    }

    pub(in crate::server) fn stage_front(&self, target: &super::helm::Target<'_>) -> Result<()> {
        for _ in 0..12 {
            let view = self.storage.load()?;
            let report = view.queue.current().ok_or("deploy: missing stage ticket")?;
            target.check(report)?;
            if self.opened(&view, report)? {
                return Ok(());
            }
            let next = self
                .step_for(Some(target))?
                .ok_or("deploy: missing stage result")?;
            if matches!(next.phase, Phase::Rejected | Phase::Queued) {
                return Err("deploy: rejected or changed proposal, see PR status".into());
            }
            if next.diagnostic.is_some() {
                return Err("deploy: unresolved outcome, retry the same PR and image".into());
            }
        }
        Err("deploy: retry the same PR and image".into())
    }

    pub(in crate::server) fn acknowledge(&self, head: &str, sdk: &str) -> Result<()> {
        let view = self.storage.load()?;
        if view.active.build.sdk != sdk {
            return Err("deploy: active Snowflake release requires a different SDK".into());
        }
        let Some(report) = view.queue.current() else {
            return Ok(());
        };
        if !self.opened(&view, report)? {
            return Ok(());
        }
        super::helm::Target {
            number: report.number,
            head,
            sdk,
        }
        .check(report)?;
        let mut done = report.clone();
        done.phase = Phase::Deployed;
        done.diagnostic = None;
        let mut queue = view.queue;
        queue.record(queue.front().ok_or("deploy: missing queue head")?, done)?;
        self.storage.save(view.revision, &queue)?;
        if self.deliver().is_err() {
            eprintln!("deploy: pending status retained in the outbox");
        }
        Ok(())
    }

    fn advance(
        &self,
        view: &mut View,
        next: &mut Queue,
        report: &mut Report,
        target: Option<&super::helm::Target<'_>>,
    ) -> Result<()> {
        if report.phase == Phase::Queued {
            let Some(proposal) = self.approved(report.number)? else {
                report.phase = Phase::Rejected;
                report.diagnostic = Some("pull request withdrawn".into());
                return Ok(());
            };
            if !report.accepts(&proposal, target) {
                report.phase = Phase::Rejected;
                report.diagnostic =
                    Some("deploy: reviewed head or SDK differs from the stage image".into());
                return Ok(());
            }
            if self.repository.main()? != proposal.base
                || self.repository.review(&proposal)? != Review::Current
            {
                return Err("deploy: main or review moved while preparing proposal".into());
            }
            report.predecessor = Some(view.active.manifest.release.clone());
            report.initial_inputs = view.inputs.clone();
            report.proposal = Some(proposal);
            report.stage = None;
            report.phase = Phase::Preparing;
            return Ok(());
        }
        let proposal = report.proposal.clone().ok_or("deploy: missing proposal")?;
        let review = self.repository.review(&proposal)?;
        let main = self.repository.main()?;
        if review == Review::MergedWithNewSha {
            let intent = report
                .intent
                .as_ref()
                .ok_or("deploy: missing verified intent")?;
            let pending = next.pending.as_mut().ok_or("deploy: missing candidate")?;
            pending.candidate.check(view, &proposal)?;
            let opened = pending
                .verified
                .as_ref()
                .ok_or("deploy: missing verification")?;
            pending.candidate.confirm(&intent.inputs, opened)?;
            if intent != &pending.intent(opened, &intent.inputs) {
                return Err("deploy: inconsistent merge intent".into());
            }
            let bound = super::confirmed(&proposal, &main)?;
            pending.candidate = pending.candidate.with_commit(&main.commit);
            let opened = pending.verified.as_mut().expect("verified above");
            opened.build = main;
            opened.manifest = pending.candidate.spec.manifest.clone();
            report.proposal = Some(bound);
            return Ok(());
        }
        if review == Review::Merged {
            let intent = report
                .intent
                .as_ref()
                .ok_or("deploy: merge without verified intent")?;
            if main != proposal.merge {
                return Err(
                    "deploy: actual main differs from verified merge, operator required".into(),
                );
            }
            if view.active.manifest.release == intent.release {
                let pending = next.pending.as_ref().ok_or("deploy: missing candidate")?;
                if pending.verified.as_ref() != Some(&view.active)
                    || pending.candidate.proposal != proposal
                    || pending.candidate.spec.layout != view.layout
                    || intent != &pending.intent(&view.active, &intent.inputs)
                {
                    return Err("deploy: opened release differs from intent".into());
                }
                // A normal writer may already have advanced the live inputs.
                // Recheck the immutable cut of the opening, not today's heads.
                pending.candidate.confirm(&intent.inputs, &view.active)?;
                if target.is_none() {
                    report.phase = Phase::Deployed;
                }
                return Ok(());
            }
        }
        if report.predecessor.as_ref() != Some(&view.active.manifest.release) {
            return Err("deploy: unexpected active pointer, operator required".into());
        }
        if review == Review::Changed {
            if target.is_some() {
                report.phase = Phase::Rejected;
            } else {
                *report = Report::queued(proposal.number);
            }
            report.diagnostic = Some("base or reviewed head changed, discarding candidate".into());
            return Ok(());
        }
        if review == Review::Current && main != proposal.base {
            return Err("deploy: inconsistent repository base".into());
        }

        let prior = report
            .intent
            .as_ref()
            .map(|i| &i.inputs)
            .unwrap_or(&report.initial_inputs);
        if prior.iter().any(|(source, batch)| {
            view.inputs
                .get(source)
                .is_none_or(|current| current < batch)
        }) {
            return Err("deploy: input registry moved backwards, operator required".into());
        }
        let result = match report.phase {
            Phase::Preparing => self.plan(view, next, report, &proposal),
            Phase::Checking => self.prepare(view, next, report, &proposal),
            Phase::Verified => return self.switch(view, report, &proposal, review),
            _ => return Err("deploy: inconsistent queue state".into()),
        };
        if let Err(error) = result {
            // Once merge was possible, even a failed recheck cannot free
            // the front. Only definitive withdrawal or confirmed open can.
            if report.intent.is_none() && !retry_preparation(&error) {
                report.phase = Phase::Rejected;
            }
            report.diagnostic = Some(error);
        }
        Ok(())
    }

    fn plan(
        &self,
        view: &View,
        next: &mut Queue,
        report: &mut Report,
        proposal: &Proposal,
    ) -> Result<()> {
        let project_run = self.repository.project_tests(proposal)?;
        if project_run.trim().is_empty() {
            return Err("deploy: missing project tests evidence".into());
        }
        let release = self.storage.release_id(view)?;
        let spec = self.storage.plan(view, proposal, &release)?;
        let (candidate, plan) = spec.assign(view, proposal, &release)?;
        next.reserved.extend(view.layout.schemas());
        next.reserved.extend(candidate.spec.layout.schemas());
        next.pending = Some(Pending {
            candidate,
            project_run,
            verified: None,
        });
        report.plan = Some(plan);
        report.phase = Phase::Checking;
        Ok(())
    }

    fn prepare(
        &self,
        view: &mut View,
        next: &mut Queue,
        report: &mut Report,
        proposal: &Proposal,
    ) -> Result<()> {
        let pending = next.pending.as_mut().ok_or("deploy: missing candidate")?;
        let candidate = &pending.candidate;
        candidate.check(view, proposal)?;
        let staged = self.storage.stage(candidate);
        // Fenced writes also advance the journal revision. Never save a
        // result over a different candidate, pointer or concurrent worker.
        let fresh = self
            .storage
            .load()
            .map_err(|_| "stale: cannot confirm the deployment after staging")?;
        if fresh.queue != view.queue
            || fresh.active != view.active
            || fresh.layout != view.layout
            || view.inputs.iter().any(|(source, batch)| {
                fresh
                    .inputs
                    .get(source)
                    .is_none_or(|current| current < batch)
            })
        {
            return Err("stale: deployment changed during preparation".into());
        }
        *view = fresh;
        staged?;
        let mut measured = view.clone();
        let result = self.storage.verify(&mut measured, candidate);
        let revision = std::mem::replace(&mut measured.revision, view.revision);
        if measured != *view
            || revision != view.revision && Some(revision) != view.revision.checked_add(1)
        {
            return Err("stale: verification moved outside the measured state".into());
        }
        view.revision = revision;
        let opened = result?;
        candidate.confirm(&view.inputs, &opened)?;
        report.intent = Some(pending.intent(&opened, &view.inputs));
        pending.verified = Some(opened);
        report.phase = Phase::Verified;
        Ok(())
    }

    fn switch(
        &self,
        view: &View,
        report: &mut Report,
        proposal: &Proposal,
        review: Review,
    ) -> Result<()> {
        let pending = view
            .queue
            .pending
            .as_ref()
            .ok_or("deploy: missing candidate")?;
        let candidate = &pending.candidate;
        candidate.check(view, proposal)?;
        let opened = pending
            .verified
            .as_ref()
            .ok_or("deploy: missing verification")?;
        let intent = report.intent.as_ref().ok_or("deploy: missing intent")?;
        if *intent != pending.intent(opened, &intent.inputs) {
            return Err("deploy: saved evidence differs from intent".into());
        }
        let check = || {
            if view.inputs != intent.inputs {
                return Err("stale: published inputs changed".into());
            }
            candidate.confirm(&view.inputs, opened)?;
            self.storage.expect(view, candidate, opened)
        };
        if let Err(error) = check() {
            if retry_preparation(&error) {
                report.phase = Phase::Checking;
                report.diagnostic = Some(error);
                return Ok(());
            }
            return Err(error);
        }
        // Never retry a failed external operation inside a journal CAS.
        // Another writer may advance during merge. The open CAS then fails,
        // leaving the intent for a new catch-up and checks of this exact tree.
        if review == Review::Current {
            self.repository.merge_if_current(proposal)?;
        }
        let result = self.repository.review(proposal)?;
        if result == Review::MergedWithNewSha {
            return Ok(());
        }
        if result != Review::Merged || self.repository.main()? != proposal.merge {
            return Err("deploy: actual commit or tree not confirmed".into());
        }
        self.storage.open(view, candidate, opened, &view.queue)?;
        // Read both systems again on the next step, even after success.
        Ok(())
    }
}

impl Candidate {
    pub(crate) fn with_commit(&self, commit: &str) -> Self {
        let mut bound = self.clone();
        bound.proposal.merge.commit = commit.to_owned();
        bound.spec.manifest.commit = commit.to_owned();
        bound
    }
}

impl Pending {
    fn intent(&self, opened: &Opened, inputs: &BTreeMap<String, u64>) -> Intent {
        Intent {
            release: opened.manifest.release.clone(),
            generation: opened.generation.clone(),
            slice_id: opened.slice_id.clone(),
            data_run: opened.run_id.clone(),
            project_run: self.project_run.clone(),
            reused: self.candidate.reused,
            inputs: inputs.clone(),
        }
    }
}
