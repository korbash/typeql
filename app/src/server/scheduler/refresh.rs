use super::{release, Build, Config, Database, Journal, ModelBuilder, Result, Runner};
use crate::refresh::{prepare, saved_plan};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use typeql_protocol::refresh::{
    Action, Address, Discovery, Mode, RefreshPlan, RefreshReceipt, RefreshRequest, ReleaseRequest,
    SchemaProfile,
};

/// The only write path of a bound plan. SQLite records each attempt in its
/// local journal. Snowflake fences it with a journal grant.
pub(crate) trait Writer {
    fn bootstrap(&self) -> bool;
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
    pub active: Option<&'a dyn super::ActiveRelease>,
}

impl Writer for Local<'_> {
    fn bootstrap(&self) -> bool {
        self.bootstrap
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
    pub error: Option<String>,
}

pub(in crate::server) struct ReceiptStatus<'a> {
    pub plan_id: Option<&'a str>,
    pub completed_at: Option<u64>,
    pub deadline: Option<u64>,
}

impl Task {
    /// A failed discovery says nothing about the previous receipt.
    /// A successful empty observation, however, supersedes it.
    pub(in crate::server) fn observed_receipt(&self) -> Option<ReceiptStatus<'_>> {
        (self.error.is_none() || self.plan_id.is_some()).then_some(ReceiptStatus {
            plan_id: self.plan_id.as_deref(),
            completed_at: self.completed_at,
            deadline: self.deadline,
        })
    }

    fn new(target: &str) -> Self {
        Self {
            target: target.into(),
            plan_id: None,
            completed_at: None,
            deadline: None,
            overdue_seconds: None,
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
        let mut advanced = false;
        loop {
            let plan = self.bind(request.clone())?;
            task.observe(&plan)?;
            let source = plan.definition.mode == Mode::Ingest;
            let candidate = self.candidate;
            if plan.reads.iter().any(|a| failed.contains(a)) {
                return Err("blocked by a failed input".into());
            }
            if plan.definition.view && plan.action == Action::Verify {
                return Ok(advanced);
            }
            if source && plan.action == Action::Verify && !explicit {
                return Ok(advanced);
            }
            if !source
                && !plan.definition.view
                && !candidate
                && !explicit
                && !plan.schedule.as_ref().is_some_and(|s| s.due)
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
            check_transition(self.config.profile, plan.action)?;
            let receipt = self.writer.write(&plan)?;
            task.confirm(&plan, &receipt)?;
            advanced |= plan.action != Action::Verify;
            return Ok(advanced);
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
            if !self.candidate && (self.bootstrap || plan.definition.mode == Mode::Ingest) {
                continue;
            }
            if explicit.is_none_or(|t| t == target) || plan.definition.view {
                plans.push(plan);
            }
        }
        if !self.candidate {
            // Views are live. Revalidate their metadata only for the
            // selected physical work, in dependency order.
            let mut selected = BTreeSet::new();
            for plan in &plans {
                if explicit == Some(plan.definition.target.as_str())
                    || (!plan.definition.view && plan.definition.every.is_some())
                {
                    selected.insert(plan.definition.address.clone());
                }
            }
            loop {
                let count = selected.len();
                for plan in &plans {
                    if selected.contains(&plan.definition.address) {
                        selected.extend(plan.reads.iter().cloned());
                    }
                }
                if selected.len() == count {
                    break;
                }
            }
            plans.retain(|p| !p.definition.view || selected.contains(&p.definition.address));
        }
        let mut derived = plans;
        let mut tasks = Vec::new();
        let mut failed = BTreeSet::new();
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

fn check_transition(profile: SchemaProfile, action: Action) -> Result<()> {
    if profile == SchemaProfile::Snowflake && action == Action::Reset {
        return Err("server: Snowflake reset requires a separate private generation".into());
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
            check_transition(sf, action).unwrap();
        }
        assert!(check_transition(sf, Action::Reset).is_err());
        check_transition(SchemaProfile::Sqlite, Action::Reset).unwrap();
    }
}
