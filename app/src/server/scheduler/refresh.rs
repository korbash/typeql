use super::{release, Build, Config, Database, Journal, ModelBuilder, Result, Runner};
use crate::cli::refresh::{prepare, saved_plan};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use typeql_protocol::refresh::{
    Action, Address, Discovery, Mode, RefreshPlan, RefreshReceipt, RefreshRequest, ReleaseRequest,
    SchemaProfile,
};

/// The only write path of a bound plan. SQLite records each attempt in its
/// local journal. Snowflake fences it with the shared writer revision.
pub(crate) trait Writer {
    fn bootstrap(&self) -> bool;
    fn deliveries_only(&self) -> bool;
    fn published(&self, source: &Address) -> Result<bool>;
    fn discover(&self, plan: &RefreshPlan) -> Result<Option<Discovery>>;
    fn write(&self, plan: &RefreshPlan) -> Result<RefreshReceipt>;
}

/// A SQLite generation, journaled unless it is a private candidate.
pub(super) struct Local<'a> {
    pub config: &'a Config,
    pub build: &'a Build,
    pub runner: &'a Runner,
    pub journal: Option<&'a Journal>,
    pub bootstrap: bool,
    pub deliveries_only: bool,
    pub active: Option<&'a dyn super::ActiveRelease>,
}

impl Writer for Local<'_> {
    fn bootstrap(&self) -> bool {
        self.bootstrap
    }
    fn deliveries_only(&self) -> bool {
        self.deliveries_only
    }
    fn published(&self, source: &Address) -> Result<bool> {
        published(source)
    }
    fn discover(&self, plan: &RefreshPlan) -> Result<Option<Discovery>> {
        self.runner.discover(plan)
    }

    fn write(&self, plan: &RefreshPlan) -> Result<RefreshReceipt> {
        let Some(journal) = self.journal else {
            return self.runner.execute(plan);
        };
        journal.execute_with(self.build, plan, self.runner, |tx| {
            if let Some(active) = self.active {
                let selected =
                    super::current(tx, self.config, active)?.ok_or("release disappeared")?;
                if selected.build != *self.build
                    || selected.db != self.runner.path()
                    || selected.bootstrap != self.bootstrap
                {
                    return Err("stale: scheduler release changed before dispatch".into());
                }
            } else if Journal::current(tx)?.is_some()
                || Journal::pinned(tx)?.as_ref() != Some(self.build)
            {
                return Err("stale: initial generation already opened".into());
            }
            Ok(())
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Task {
    pub target: String,
    pub plan_id: Option<String>,
    pub completed_at: Option<u64>,
    pub deadline: Option<u64>,
    pub overdue_seconds: Option<u64>,
    pub queued_batches: Option<u64>,
    pub error: Option<String>,
}

impl Task {
    fn new(target: &str) -> Self {
        Self {
            target: target.into(),
            plan_id: None,
            completed_at: None,
            deadline: None,
            overdue_seconds: None,
            queued_batches: None,
            error: None,
        }
    }

    fn observe(&mut self, plan: &RefreshPlan) -> Result<()> {
        let state = plan
            .request
            .discovery
            .as_ref()
            .ok_or("missing refresh discovery")?;
        self.deadline = plan.schedule.as_ref().and_then(|s| s.deadline);
        self.overdue_seconds = self.deadline.map(|at| state.now.saturating_sub(at));
        self.completed_at = state.previous.as_ref().map(|r| r.completed_at);
        self.plan_id = state.previous.as_ref().map(|r| r.plan_id.clone());
        if plan.definition.mode == Mode::Ingest {
            let input = state.intervals.first().ok_or("missing registry interval")?;
            self.queued_batches = Some(
                state
                    .available_through
                    .unwrap_or(input.to.version)
                    .saturating_sub(input.from.as_ref().map_or(0, |p| p.version)),
            );
        }
        Ok(())
    }

    fn confirm(&mut self, plan: &RefreshPlan, receipt: &RefreshReceipt) -> Result<()> {
        plan.accept(receipt)?;
        self.plan_id = Some(receipt.plan_id.clone());
        self.completed_at = Some(receipt.completed_at);
        if let Some(interval) = plan.definition.every {
            self.deadline = Some(
                receipt
                    .completed_at
                    .checked_add(interval)
                    .ok_or("refresh deadline overflow")?,
            );
            self.overdue_seconds = Some(0);
        }
        if plan.definition.mode == Mode::Ingest {
            self.queued_batches = Some(
                plan.continuation()
                    .map_or(0, |(through, available)| available - through),
            );
        }
        Ok(())
    }
}

pub(super) struct Cycle<'a> {
    pub config: &'a Config,
    pub model: &'a ModelBuilder,
    pub build: &'a Build,
    pub request: &'a ReleaseRequest,
    pub writer: &'a dyn Writer,
    pub candidate: bool,
    pub bootstrap: bool,
}

impl Cycle<'_> {
    fn bind(&self, request: RefreshRequest) -> Result<RefreshPlan> {
        let plan = prepare(
            request,
            Some(|plan: &RefreshPlan| self.writer.discover(plan)),
            |request, base_only| saved_plan(self.model, request, base_only),
        )?;
        if self.request.targets.get(&plan.definition.target) != Some(&plan.definition.address)
            || release(self.config, self.model, self.build, None)? != *self.request
        {
            return Err("stale: refresh target changed before execution".into());
        }
        Ok(plan)
    }

    fn process(
        &self,
        task: &mut Task,
        request: &mut RefreshRequest,
        explicit: bool,
        failed: &BTreeSet<Address>,
    ) -> Result<bool> {
        let mut through = None;
        let mut advanced = false;
        loop {
            let plan = self.bind(request.clone())?;
            task.observe(&plan)?;
            let source = plan.definition.mode == Mode::Ingest;
            let candidate = self.candidate;
            if plan.reads.iter().any(|a| failed.contains(a)) {
                return Err("blocked by a failed input".into());
            }
            if source && plan.action == Action::Verify && !explicit {
                return Ok(advanced);
            }
            if !source && !candidate && !explicit && !plan.schedule.as_ref().is_some_and(|s| s.due)
            {
                return Ok(advanced);
            }
            if candidate && plan.action == Action::Verify {
                return Ok(advanced);
            }
            if plan.action == Action::FullRequired && !source && !request.full {
                // A full comparison gets its own fresh set of pins. If it
                // needs a new generation, check_transition refuses the reset.
                request.full = true;
                continue;
            }
            if !plan.action.executable() {
                return Err(format!("unavailable refresh action {:?}", plan.action));
            }
            check_transition(
                self.config.profile,
                plan.action,
                plan.definition.history.is_some(),
            )?;
            let receipt = self.writer.write(&plan)?;
            task.confirm(&plan, &receipt)?;
            advanced |= plan.action != Action::Verify;
            request.reset = false;
            let Some((position, available)) = plan.continuation() else {
                return Ok(advanced);
            };
            // Stop at the initial high water mark even on a busy stream.
            // A later wake handles arrivals beyond that mark.
            if position >= *through.get_or_insert(available) {
                return Ok(advanced);
            }
        }
    }

    pub fn refresh(&self, explicit: Option<&str>, resets: &BTreeSet<String>) -> Result<Vec<Task>> {
        let mut plans = Vec::new();
        for target in self.request.targets.keys() {
            let request = RefreshRequest {
                target: target.clone(),
                scope: Some(self.config.scope.clone()),
                dialect: self.request.dialect.clone(),
                full: false,
                reset: resets.contains(target),
                discovery: None,
            };
            let plan = saved_plan(self.model, &request, false)?;
            // A delivery does not make a derived table due. The timer
            // still discovers every target even without a prior receipt.
            if self.writer.deliveries_only() && plan.definition.mode != Mode::Ingest {
                continue;
            }
            if self.bootstrap && !self.candidate {
                if let Some(source) = plan.definition.input.as_ref() {
                    if !self.writer.published(source)? {
                        continue;
                    }
                } else {
                    continue;
                }
            }
            if explicit.is_none_or(|t| t == target) {
                plans.push(plan);
            }
        }
        let (mut sources, mut derived): (Vec<_>, Vec<_>) = plans
            .into_iter()
            .partition(|p| p.definition.mode == Mode::Ingest);
        let mut tasks = Vec::new();
        let mut failed = BTreeSet::new();
        let mut waiting = Vec::<(RefreshPlan, Task)>::new();
        // Incoming and outgoing integrity checks can read each other.
        // Each attempt validates against the committed heads. Only a
        // confirmed change of a checked relation can unblock that attempt.
        while let Some(mut plan) = next_plan(&mut sources) {
            let mut task = Task::new(&plan.definition.target);
            match self.process(&mut task, &mut plan.request, explicit.is_some(), &failed) {
                Ok(changed) => {
                    tasks.push(task);
                    if changed {
                        let dependents = waiting.extract_if(.., |(other, _)| {
                            other
                                .check_reads
                                .iter()
                                .any(|(a, _)| *a == plan.definition.address)
                        });
                        sources.extend(dependents.map(|(retry, _)| retry));
                    }
                }
                Err(error) => {
                    task.error = Some(error);
                    waiting.push((plan, task));
                }
            }
        }
        // Every requeue removes one completed source permanently. If no
        // source advances, keep the failures and block downstream refresh.
        for (plan, task) in waiting {
            if self.candidate {
                return Err(format!(
                    "cannot prepare {}: {}",
                    task.target,
                    task.error.unwrap()
                ));
            }
            failed.insert(plan.definition.address);
            tasks.push(task);
        }
        while let Some(mut plan) = next_plan(&mut derived) {
            let mut task = Task::new(&plan.definition.target);
            if let Err(error) =
                self.process(&mut task, &mut plan.request, explicit.is_some(), &failed)
            {
                if self.candidate {
                    return Err(format!("cannot prepare {}: {error}", task.target));
                }
                failed.insert(plan.definition.address);
                task.error = Some(error);
            }
            tasks.push(task);
        }
        Ok(tasks)
    }
}

// Prefer a source with no outstanding dependencies. In an integrity
// cycle the adapter's pinned checks decide which source can advance first.
fn next_plan(plans: &mut Vec<RefreshPlan>) -> Option<RefreshPlan> {
    if plans.is_empty() {
        return None;
    }
    let i = plans
        .iter()
        .position(|p| {
            !plans.iter().any(|other| {
                p.definition.address != other.definition.address
                    && p.reads.contains(&other.definition.address)
            })
        })
        .unwrap_or(0);
    Some(plans.remove(i))
}

// Bootstrap can accept the first published source while related suppliers
// are still preparing their snapshots. Discovery revalidates the full registry.
fn published(source: &Address) -> Result<bool> {
    let raw = std::env::var_os("TYPEQL_REFRESH_RAW").ok_or("missing SQLite source")?;
    let db = rusqlite::Connection::open_with_flags(raw, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| "cannot read initial registry")?;
    let registry = std::env::var("TYPEQL_REFRESH_BATCHES").unwrap_or_else(|_| "raw.BATCHES".into());
    let (_, name) = registry.split_once('.').ok_or("invalid registry address")?;
    let name = name.replace('"', "\"\"");
    db.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM \"{name}\" WHERE source=? AND batch_id=1)"),
        [source.scan()],
        |r| r.get(0),
    )
    .map_err(|_| "cannot read initial registry".into())
}

// A state-history reset retains every revision and first-batch reference.
// SQLite currently supplies just the new prefix for independent verification.
// Reject that transition before dispatch, including on a private candidate.
fn check_transition(profile: SchemaProfile, action: Action, history: bool) -> Result<()> {
    if profile == SchemaProfile::Snowflake && action == Action::Reset {
        return Err("server: Snowflake reset requires a separate private generation".into());
    }
    if profile == SchemaProfile::Sqlite && history && action == Action::Reset {
        return Err(
            "SQLite history reset requires independently verified supplier prefixes for every retained generation. Only the current prefix is available".into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snowflake_full_comparison_does_not_authorize_a_reset() {
        let sf = SchemaProfile::Snowflake;
        for action in [Action::Initial, Action::Full, Action::Incremental] {
            check_transition(sf, action, false).unwrap();
        }
        for history in [true, false] {
            assert!(check_transition(sf, Action::Reset, history).is_err());
        }
    }

    #[test]
    fn only_a_history_reset_needs_evidence_for_multiple_supplier_generations() {
        let sqlite = SchemaProfile::Sqlite;
        for action in [
            Action::Ingest,
            Action::Verify,
            Action::Full,
            Action::Initial,
        ] {
            check_transition(sqlite, action, true).unwrap();
        }
        check_transition(sqlite, Action::Reset, false).unwrap();
        let reason = check_transition(sqlite, Action::Reset, true).unwrap_err();
        assert!(reason.contains("every retained generation"));
    }
}
