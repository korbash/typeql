//! Release a consumer's reviewed merge tree. The durable intent precedes
//! the repository CAS. Only a read of *both* systems can finish an intent.
//! No request from a loader, reader or ordinary push enters this queue.
use super::{Build, Config, ConsumerRepository, Journal, Result};
use rusqlite::Transaction;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod adapter;
pub mod github;
pub use adapter::{enqueue, once, report, run};

mod helm;
pub(super) use helm::Target;
pub use helm::{activate, managed, stage};
mod log;
pub(super) use log::paused;
pub mod snowflake;
mod sqlite;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(super) fn with_paused_publication<T>(journal: &Journal, check: impl FnOnce() -> T) -> T {
    log::enqueue(journal, 1).unwrap();
    let mut item = log::front(journal).unwrap().unwrap();
    let mut report = item.report.clone();
    report.phase = Phase::Preparing;
    item.record(journal, &report).unwrap();
    let value = check();
    report.phase = Phase::Rejected;
    item.record(journal, &report).unwrap();
    value
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub number: u64,
    pub base: Build,
    pub head: String,
    /// Prepared, immutable merge commit, including the tree and SDK pin.
    pub merge: Build,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Review {
    Current,
    /// Definitely not merged, and no outstanding write can still succeed.
    Changed,
    Merged,
    /// Only the built-in GitHub client can attest the actual merge SHA
    /// against a recorded intent, merge actor, parents and identical tree.
    #[serde(skip)]
    MergedWithNewSha,
}

/// Trusted consumer integration. An uncertain observation, including an
/// outstanding merge request, must return Err. Never infer a merge from a
/// matching tree, a closed PR, or an earlier RPC response.
pub trait PullRequests: ConsumerRepository {
    /// None means closed or no longer admitted by the protected queue.
    fn approved(&self, number: u64) -> Result<Option<Proposal>>;
    /// Authoritative status of this exact proposal, including its parents.
    fn review(&self, proposal: &Proposal) -> Result<Review>;
    /// Require the reviewed base, head and tree. The external adapter must
    /// perform an exact commit CAS. GitHub only offers a head CAS, so the
    /// built-in client separately verifies the result before publication.
    fn merge_if_current(&self, proposal: &Proposal) -> Result<()>;
    /// Run the project's tests in isolation, without writer privileges.
    /// Return the successful run identifier for this exact merge.
    fn project_tests(&self, proposal: &Proposal) -> Result<String>;
    /// Idempotent by event. Ignore deliveries older than the last event.
    fn publish(&self, event: i64, report: &Report) -> Result<()>;
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub affected: Vec<String>,
    #[serde(default)]
    pub bindings_changed: bool,
    /// Changes of physical input address only, on the private clone.
    #[serde(default)]
    pub resets: std::collections::BTreeSet<String>,
    #[serde(default)]
    pub paused_at: Option<typeql_protocol::refresh::Position>,
    pub retired: Vec<String>,
    /// Physically shared with the active generation, not merely equal data.
    pub reused: Vec<String>,
    pub isolated: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Intent {
    pub release: String,
    pub slice_id: String,
    pub generation: String,
    pub reused: bool,
    pub project_run: String,
    pub data_run: String,
    pub inputs: BTreeMap<String, u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Queued,
    Preparing,
    Checking,
    Verified,
    Rejected,
    Deployed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub number: u64,
    pub phase: Phase,
    /// Only while the managed GitHub ticket is waiting for its first step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stage: Option<github::Stage>,
    pub proposal: Option<Proposal>,
    pub predecessor: Option<String>,
    pub initial_inputs: BTreeMap<String, u64>,
    pub plan: Option<Plan>,
    pub intent: Option<Intent>,
    /// An error with a nonterminal phase holds the front of the queue.
    pub diagnostic: Option<String>,
}

impl Report {
    fn queued(number: u64) -> Self {
        Self {
            number,
            phase: Phase::Queued,
            stage: None,
            proposal: None,
            predecessor: None,
            initial_inputs: BTreeMap::new(),
            plan: None,
            intent: None,
            diagnostic: None,
        }
    }

    fn pauses_increments(&self) -> bool {
        matches!(
            self.phase,
            Phase::Preparing | Phase::Checking | Phase::Verified
        )
    }

    fn terminal(&self) -> bool {
        matches!(self.phase, Phase::Rejected | Phase::Deployed)
    }

    fn accepts(&self, proposal: &Proposal, target: Option<&helm::Target<'_>>) -> bool {
        target.is_none_or(|t| t.matches(proposal))
            && self.stage.as_ref().is_none_or(|s| s.matches(proposal))
    }
}

// The scheduler adds a target prefix to executor errors. Losing the writer
// race or observing a different cut is not a verdict on this PR.
fn retry_preparation(error: &str) -> bool {
    error.starts_with("deploy adapter:")
        || error.starts_with("stale:")
        || error.contains(": stale:")
        || error.ends_with("server: refresh in progress")
        || error.ends_with("server: stale refresh build")
        || error.ends_with("server: stale refresh completion")
}

/// Server-side entry points only. Poll step after restart, on new events,
/// and periodically. Replaying a status delivery cannot publish a release.
pub struct Queue<'a, R> {
    pub config: &'a Config,
    pub journal: &'a Journal,
    pub repository: &'a R,
}

impl<R: PullRequests> Queue<'_, R> {
    pub fn enqueue(&self, number: u64) -> Result<i64> {
        if self.approved(number)?.is_none() {
            return Err("deploy: expected an approved pull request".into());
        }
        log::enqueue(self.journal, number)
    }

    pub fn report(&self, ticket: i64) -> Result<Report> {
        log::report(self.journal, ticket)
    }

    pub fn step(&self) -> Result<Option<Report>> {
        self.advance(&sqlite::Driver::new(
            self.config,
            self.journal,
            self.repository,
        ))
    }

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

    fn advance(&self, driver: &impl Releases) -> Result<Option<Report>> {
        self.advance_for(driver, None)
    }

    fn advance_for(
        &self,
        driver: &impl Releases,
        target: Option<&helm::Target<'_>>,
    ) -> Result<Option<Report>> {
        log::deliver(self.journal, self.repository)?;
        let Some(mut item) = log::front(self.journal)? else {
            return Ok(None);
        };
        if let Some(target) = target {
            target.check(&item.report)?;
        }
        let mut next = item.report.clone();
        next.diagnostic = None;
        if let Err(error) = self.run(driver, &mut item, &mut next, target) {
            // Unknown repository or database outcome. Keep all evidence
            // and the same FIFO position, including after a lost response.
            next = item.report.clone();
            next.diagnostic = Some(error);
        }
        if item.report != next {
            item.record(self.journal, &next)?;
        }
        log::deliver(self.journal, self.repository)?;
        Ok(Some(next))
    }

    fn run(
        &self,
        driver: &impl Releases,
        item: &mut log::Item,
        report: &mut Report,
        target: Option<&helm::Target<'_>>,
    ) -> Result<()> {
        if report.phase == Phase::Queued {
            let Some(p) = self.approved(report.number)? else {
                report.phase = Phase::Rejected;
                report.diagnostic = Some("pull request withdrawn".into());
                return Ok(());
            };
            if !report.accepts(&p, target) {
                report.phase = Phase::Rejected;
                report.diagnostic = Some("deploy: requested PR head or SDK changed".into());
                return Ok(());
            }
            if self.repository.main()? != p.base || self.repository.review(&p)? != Review::Current {
                return Err("deploy: main or review moved while preparing proposal".into());
            }
            // Drain admitted work before sampling the raw registry. Persist
            // the pause before releasing admission, even across a restart.
            // No SQLite transaction or GitHub RPC spans the wait.
            let _drain = self.journal.drain_increments()?;
            let (active, inputs) = self.journal.transaction(|tx| {
                item.require_front(tx)?;
                // A crashed refresh must recover on the old scheduler first.
                Journal::idle(tx)?;
                Ok((driver.active(tx)?, driver.inputs(tx)?))
            })?;
            report.proposal = Some(p);
            report.stage = None;
            report.predecessor = Some(active.release);
            report.initial_inputs = inputs;
            report.phase = Phase::Preparing;
            return item.record(self.journal, report);
        }

        let proposal = report.proposal.clone().ok_or("deploy: missing proposal")?;
        let previous = report
            .predecessor
            .clone()
            .ok_or("deploy: missing predecessor")?;
        let review = self.repository.review(&proposal)?;
        let main = self.repository.main()?;
        let active = self.journal.transaction(|tx| driver.active(tx))?;

        if review == Review::MergedWithNewSha {
            let intent = report
                .intent
                .as_ref()
                .ok_or("deploy: missing verified intent")?;
            if active.release != previous {
                return Err("deploy: predecessor changed before commit confirmation".into());
            }
            let next = confirmed(&proposal, &main)?;
            // Change the candidate and the queue head together. The normal
            // switch will recheck the complete snapshot on the next step.
            report.proposal = Some(next);
            item.record_with(self.journal, report, |tx| {
                crate::release::confirm_merge(tx, &intent.release, &proposal.merge, &main)
            })?;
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
            if active.release == intent.release {
                if active.build != proposal.merge
                    || active.slice_id != intent.slice_id
                    || active.generation != intent.generation
                    || active.data_run != intent.data_run
                {
                    return Err("deploy: opened manifest differs from intent".into());
                }
                // The Helm hook stops at the confirmed open pointer. The
                // pinned replacement pod owns the final acknowledgement.
                if target.is_none() {
                    report.phase = Phase::Deployed;
                }
                return Ok(());
            }
        }
        if active.release != previous {
            return Err("deploy: unexpected active pointer, operator required".into());
        }
        if review == Review::Changed {
            // No pending or successful merge, so a new approval may replace it.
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

        if report.phase != Phase::Verified {
            let result = (|| {
                let tests = self.repository.project_tests(&proposal)?;
                if tests.trim().is_empty() {
                    return Err("deploy: missing project test evidence".into());
                }
                driver.prepare(&proposal.merge, &previous, tests, |plan| {
                    report.plan = Some(plan);
                    report.phase = Phase::Checking;
                    item.record(self.journal, report)?;
                    log::deliver(self.journal, self.repository)
                })
            })();
            match result {
                Ok(intent) => {
                    report.intent = Some(intent);
                    report.phase = Phase::Verified;
                }
                Err(error) => {
                    // A merged tree can only be retried, never skipped.
                    if review == Review::Current && !retry_preparation(&error) {
                        report.phase = Phase::Rejected;
                    }
                    report.diagnostic = Some(error);
                }
            }
            return Ok(());
        }
        let intent = report.intent.as_ref().ok_or("deploy: missing intent")?;
        let mut guard_entered = false;
        const REBIND: &str = "deploy: confirming merge SHA";
        let switched = driver.switch(&proposal.merge, intent, |tx| {
            item.require_front(tx)?;
            if driver.active(tx)?.release != previous {
                return Err("deploy: predecessor changed".into());
            }
            if report
                .plan
                .as_ref()
                .and_then(|p| p.paused_at.as_ref())
                .is_some_and(|p| sqlite::pause().as_ref() != Some(p))
            {
                return Err("deploy: missing confirmation of the original supplier pause".into());
            }
            if driver.inputs(tx)? != intent.inputs {
                return Err("stale: published inputs changed".into());
            }
            // After this point even a 'stale' error could be a lost merge
            // response. Resolve it from the repository before any retry.
            guard_entered = true;
            match self.repository.review(&proposal)? {
                Review::Current => self.repository.merge_if_current(&proposal)?,
                Review::Merged => (),
                Review::MergedWithNewSha => return Err(REBIND.into()),
                Review::Changed => return Err("deploy: approval changed before merge".into()),
            }
            let result = self.repository.review(&proposal)?;
            if result == Review::MergedWithNewSha {
                return Err(REBIND.into());
            }
            if result != Review::Merged || self.repository.main()? != proposal.merge {
                return Err("deploy: actual commit or tree not confirmed".into());
            }
            Ok(())
        });
        if let Err(error) = switched {
            if guard_entered && error == REBIND {
                // Roll back the attempted open. Confirm the new commit on
                // the next step without emitting a spurious failure status.
                return Ok(());
            }
            if !guard_entered && error.starts_with("stale:") {
                report.phase = Phase::Preparing;
                report.diagnostic = Some(error);
                return Ok(());
            }
            return Err(error);
        }
        // Keep the durable intent until the next iteration observes both
        // main and the new pointer. This is also the lost-ack path.
        Ok(())
    }
}

fn confirmed(proposal: &Proposal, main: &Build) -> Result<Proposal> {
    main.validate()?;
    let mut next = proposal.clone();
    next.merge.commit.clone_from(&main.commit);
    if next.merge != *main
        || main.commit == proposal.base.commit
        || main.commit == proposal.merge.commit
    {
        return Err("deploy: actual merge differs from checked tree, SDK or build".into());
    }
    Ok(next)
}

struct Active {
    build: Build,
    generation: String,
    data_run: String,
    release: String,
    slice_id: String,
}

/// The SQLite implementation supplies the same writer fence to the manifest
/// CAS, the last input check and the protected repository operation.
trait Releases {
    fn active(&self, tx: &Transaction<'_>) -> Result<Active>;
    fn inputs(&self, tx: &Transaction<'_>) -> Result<BTreeMap<String, u64>>;
    fn prepare(
        &self,
        build: &Build,
        previous: &str,
        tests: String,
        planned: impl FnOnce(Plan) -> Result<()>,
    ) -> Result<Intent>;
    fn switch(
        &self,
        build: &Build,
        intent: &Intent,
        before: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<()>;
}
