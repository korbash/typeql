//! Last observations for the local operator. Discovery and the committed
//! archive determine work. A remembered error never moves a deadline.
use super::{
    api::{Change, Store},
    scheduler::{self, ReceiptStatus, Task},
    Record, Result, Server,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Observation {
    observed_at: u64,
    plan_id: Option<String>,
    completed_at: Option<u64>,
    deadline: Option<u64>,
    error: Option<String>,
}

impl Observation {
    fn update(&self, task: &Task, now: u64) -> Self {
        let receipt = task.observed_receipt().unwrap_or(ReceiptStatus {
            plan_id: self.plan_id.as_deref(),
            completed_at: self.completed_at,
            deadline: self.deadline,
        });
        let mut next = Self {
            observed_at: self.observed_at,
            plan_id: receipt.plan_id.map(str::to_owned),
            completed_at: receipt.completed_at,
            deadline: receipt.deadline,
            error: task.error.as_deref().map(|message| {
                // SQL and driver diagnostics never enter a stored status.
                match message {
                    "blocked by a failed input" => "dependency",
                    text if text.starts_with("stale:") => "stale",
                    text if text.starts_with("check:") => "check_failed",
                    text if text.starts_with("registry:") => "invalid_delivery",
                    _ => "refresh_failed",
                }
                .to_owned()
            }),
        };
        if next != *self || self.observed_at == 0 {
            next.observed_at = now;
        }
        next
    }

    fn summary(&self, target: &str, now: u64) -> Value {
        json!({
            "target":target,
            "observed_at":self.observed_at,
            "plan_id":self.plan_id,
            "completed_at":self.completed_at,
            "deadline":self.deadline,
            "overdue_seconds":self.deadline.map(|t| now.saturating_sub(t)),
            "error":self.error,
        })
    }
}

impl Record {
    /// HTTP delivery advances the run archive independently of the
    /// scheduler. Overlay these observations only for the status reply.
    pub(super) fn observe_ingest(
        &mut self,
        mut expected: BTreeMap<String, typeql_protocol::refresh::Definition>,
        receipts: Vec<typeql_protocol::refresh::RefreshReceipt>,
    ) -> Result<()> {
        let now = scheduler::now()?;
        for r in receipts {
            let target = &r.definition.target;
            if expected.remove(target).as_ref() != Some(&r.definition) {
                return Err("server: ambiguous or changed Snowflake ingest head".into());
            }
            self.tasks.insert(
                target.clone(),
                Observation {
                    observed_at: now,
                    plan_id: Some(r.plan_id),
                    completed_at: Some(r.completed_at),
                    deadline: None,
                    error: None,
                },
            );
        }
        if !expected.is_empty() {
            return Err("server: missing Snowflake ingest head".into());
        }
        Ok(())
    }

    /// Keep observations in the opening CAS itself. The first idle pass
    /// must not advance the journal position just to rediscover these heads.
    pub(super) fn opening_tasks(&mut self, opened: &super::Opened, tasks: &[Task]) -> Result<()> {
        let heads: BTreeMap<_, _> = opened
            .snapshot
            .heads
            .iter()
            .map(|r| (&r.definition.target, r))
            .collect();
        let now = scheduler::now()?;
        self.tasks.clear();
        for task in tasks {
            // A concurrent bootstrap pass may have installed a newer head.
            // Let normal discovery fill any gap instead of recording stale work.
            if heads.get(&task.target).is_some_and(|head| {
                task.plan_id.as_ref() == Some(&head.plan_id)
                    && task.completed_at == Some(head.completed_at)
            }) {
                self.tasks.insert(
                    task.target.clone(),
                    Observation::default().update(task, now),
                );
            }
        }
        Ok(())
    }

    pub(super) fn schedule(&self) -> Result<Value> {
        let now = scheduler::now()?;
        let tasks: Vec<_> = self
            .tasks
            .iter()
            .map(|(target, task)| task.summary(target, now))
            .collect();
        let inputs: BTreeMap<_, _> = self
            .inputs
            .iter()
            .map(|(address, input)| {
                (
                    address,
                    json!({"generation":input.generation, "bootstrap":input.bootstrap}),
                )
            })
            .collect();
        let candidate = self.queue.candidate().map(|c| {
            json!({
                "generation": c.generation, "release": c.spec.manifest.release,
                "reused":c.reused, "build_id":c.proposal.merge.build_id,
            })
        });
        Ok(json!({
            "tasks":tasks,
            "inputs": inputs,
            "candidate":candidate,
            "checks":self.checks,
            "candidate_checks":self.candidate_check,
        }))
    }
}

impl<B: Store> Server<B> {
    /// An older pass cannot replace a newer observation or a different
    /// generation's status, even when both were built from the same commit.
    pub(super) fn record_tasks(&self, prior: &Record, tasks: &[Task]) -> Result<()> {
        let now = scheduler::now()?;
        let mut observed = prior.tasks.clone();
        for task in tasks {
            let item = observed.entry(task.target.clone()).or_default();
            *item = item.update(task, now);
        }
        if observed == prior.tasks {
            return Ok(());
        }
        let (revision, mut record) = self.initialized()?;
        if record.operation.is_some()
            || record.generation != prior.generation
            || record.current() != prior.current()
            || record.active.as_ref().map(|a| &a.manifest.release)
                != prior.active.as_ref().map(|a| &a.manifest.release)
            || record.tasks != prior.tasks
        {
            return Err("stale: refresh results belong to a superseded release or pass".into());
        }
        record.tasks = observed;
        if !self.commit(revision, &record, Change::Save)? {
            return Err("stale: writer advanced before recording refresh status".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_input_does_not_advance_the_last_receipt_or_deadline() {
        let mut task = Task {
            target: "sales".into(),
            plan_id: Some("committed".into()),
            completed_at: Some(10),
            deadline: Some(20),
            overdue_seconds: Some(0),
            error: None,
        };
        let observed = Observation::default().update(&task, 10);
        assert_eq!(observed, observed.update(&task, 12));
        task.plan_id = None;
        task.completed_at = None;
        task.deadline = None;
        task.error = Some("private driver diagnostic".into());
        let next = observed.update(&task, 31);
        let status = next.summary(&task.target, 42);
        assert_eq!(status["completed_at"], 10);
        assert_eq!(status["plan_id"], "committed");
        assert_eq!(status["overdue_seconds"], 22);
        assert_eq!(status["error"], "refresh_failed");
        assert_eq!(next, next.update(&task, 43));

        // A later failure after observing a new head must keep that head.
        task.plan_id = Some("new".into());
        task.completed_at = Some(45);
        task.deadline = Some(55);
        let fresh = next.update(&task, 46);
        assert_eq!(fresh.plan_id, task.plan_id);
        assert_eq!(fresh.completed_at, Some(45));
        assert_eq!(fresh.deadline, Some(55));

        task.error = None;
        task.plan_id = None;
        task.completed_at = None;
        task.deadline = None;
        assert_eq!(
            fresh.update(&task, 47),
            Observation {
                observed_at: 47,
                ..Observation::default()
            }
        );
    }
}
