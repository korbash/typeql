//! Last observation for operators. A failed discovery can hide current
//! backlog, but cannot erase a previously observed committed receipt.
use super::{generation, now, pinned_generation, Config, Journal, Result, Selection, Task};
use rusqlite::{params, OptionalExtension, Transaction};
use serde_json::{json, Value};

pub(super) fn record(
    tx: &Transaction<'_>,
    selection: &Selection,
    tasks: &mut [Task],
) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS tq_server_schedule(
            build_id TEXT NOT NULL, generation TEXT NOT NULL, target TEXT NOT NULL,
            observed_at INTEGER NOT NULL, task TEXT NOT NULL,
            PRIMARY KEY(build_id,generation,target))",
    )
    .map_err(|e| e.to_string())?;
    let time = now()?;
    let build = &selection.build.build_id;
    let db = selection.db.to_str().ok_or("invalid generation path")?;
    for task in tasks {
        if task.observed_receipt().is_none() {
            let previous: Option<String> = tx
                .query_row(
                    "SELECT task FROM tq_server_schedule
                     WHERE build_id=? AND generation=? AND target=?",
                    params![build, db, task.target],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if let Some(previous) = previous {
                let prior: Task =
                    serde_json::from_str(&previous).map_err(|_| "invalid prior schedule status")?;
                task.completed_at = prior.completed_at;
                task.plan_id = prior.plan_id;
                task.deadline = prior.deadline;
                task.overdue_seconds = prior.deadline.map(|at| time.saturating_sub(at));
            }
        }
        tx.execute(
            "INSERT INTO tq_server_schedule VALUES(?,?,?,?,?)
             ON CONFLICT(build_id,generation,target) DO UPDATE SET
             observed_at=excluded.observed_at, task=excluded.task",
            params![
                build,
                db,
                task.target,
                time,
                serde_json::to_string(task).map_err(|e| e.to_string())?
            ],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn status(tx: &Transaction<'_>, config: &Config) -> Result<Value> {
    let Some(build) = Journal::current(tx)?.or(Journal::pinned(tx)?) else {
        return Ok(json!({"tasks":[],"verification":null}));
    };
    let path = generation(config, &pinned_generation(tx)?)?;
    let db = path.to_str().ok_or("invalid generation path")?;
    let exists = |name: &str| {
        tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name=? AND type='table')",
            [name],
            |r| r.get::<_, bool>(0),
        )
        .map_err(|e| e.to_string())
    };
    let mut tasks = Vec::new();
    let time = now()?;
    if exists("tq_server_schedule")? {
        let mut statement = tx
            .prepare(
                "SELECT task, observed_at FROM tq_server_schedule
             WHERE build_id=? AND generation=? ORDER BY target",
            )
            .map_err(|e| e.to_string())?;
        let rows = statement
            .query_map(params![build.build_id, db], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (task, observed_at) = row.map_err(|e| e.to_string())?;
            let mut task: Task = serde_json::from_str(&task).map_err(|_| "invalid task status")?;
            task.overdue_seconds = task.deadline.map(|at| time.saturating_sub(at));
            let mut task = serde_json::to_value(task).map_err(|e| e.to_string())?;
            task["observed_at"] = json!(observed_at);
            tasks.push(task);
        }
    }
    let mut verification = Value::Null;
    if exists("tq_server_checks")? {
        let latest: Option<(String, u64)> = tx
            .query_row(
                "SELECT report,finished_at FROM tq_server_checks
             WHERE build_id=? AND generation=? AND candidate=0 ORDER BY id DESC LIMIT 1",
                params![build.build_id, db],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some((report, finished_at)) = latest {
            verification =
                serde_json::from_str(&report).map_err(|_| "invalid verification status")?;
            verification["finished_at"] = json!(finished_at);
        }
    }
    Ok(json!({"tasks":tasks,"verification":verification}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::Build;

    #[test]
    fn unavailable_discovery_preserves_confirmed_deadline_only_for_same_generation() {
        let mut connection = rusqlite::Connection::open_in_memory().unwrap();
        let tx = connection.transaction().unwrap();
        let mut selected = Selection {
            build: Build {
                commit: "main".into(),
                tree: "tree".into(),
                sdk: "sdk".into(),
                build_id: "build".into(),
            },
            db: "first".into(),
            bootstrap: false,
        };
        let empty = || Task {
            target: "dwh.T".into(),
            plan_id: None,
            completed_at: None,
            deadline: None,
            overdue_seconds: None,
            error: Some("cannot discover".into()),
        };
        record(
            &tx,
            &selected,
            &mut [Task {
                plan_id: Some("committed".into()),
                completed_at: Some(5),
                deadline: Some(15),
                error: None,
                ..empty()
            }],
        )
        .unwrap();
        let mut failed = [empty()];
        record(&tx, &selected, &mut failed).unwrap();
        assert_eq!(failed[0].plan_id.as_deref(), Some("committed"));
        assert_eq!(failed[0].completed_at, Some(5));
        assert_eq!(failed[0].deadline, Some(15));
        assert!(failed[0].overdue_seconds.unwrap() > 0);
        assert!(failed[0].error.is_some());

        let mut newer = [Task {
            plan_id: Some("new".into()),
            completed_at: Some(20),
            deadline: Some(30),
            ..empty()
        }];
        record(&tx, &selected, &mut newer).unwrap();
        assert_eq!(newer[0].plan_id.as_deref(), Some("new"));
        assert_eq!(newer[0].completed_at, Some(20));
        assert_eq!(newer[0].deadline, Some(30));

        selected.db = "second".into();
        let mut failed = [empty()];
        record(&tx, &selected, &mut failed).unwrap();
        assert!(failed[0].plan_id.is_none());
        assert!(failed[0].deadline.is_none());
    }
}
