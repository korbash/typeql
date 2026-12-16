//! Untimed replay of derived jobs. All amounts in these
//! fixtures are small exact integers, even when SQLite stores them as REAL.
use super::{number, Result};
use rusqlite::{
    functions::{Aggregate, Context, FunctionFlags},
    types::Value as SqlValue,
    Connection, StatementStatus,
};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{
    atomic::{AtomicI64, Ordering::Relaxed},
    Arc,
};
use typeql_protocol::refresh::{Address, Job, JobRole, Stage};

#[derive(Default, Clone)]
struct Steps(Arc<AtomicI64>);

struct Measure {
    count: bool,
    steps: Steps,
}

impl Aggregate<Option<f64>, SqlValue> for Measure {
    fn init(&self, _: &mut Context<'_>) -> rusqlite::Result<Option<f64>> {
        Ok(None)
    }

    fn step(&self, ctx: &mut Context<'_>, state: &mut Option<f64>) -> rusqlite::Result<()> {
        self.steps.0.fetch_add(1, Relaxed);
        let value = if self.count {
            (ctx.is_empty() || ctx.get_raw(0) != rusqlite::types::ValueRef::Null).then_some(1.0)
        } else {
            ctx.get::<Option<f64>>(0)?
        };
        if let Some(value) = value {
            *state = Some(state.unwrap_or_default() + value);
        }
        Ok(())
    }

    fn finalize(
        &self,
        _: &mut Context<'_>,
        state: Option<Option<f64>>,
    ) -> rusqlite::Result<SqlValue> {
        let value = state.flatten();
        Ok(if self.count {
            SqlValue::Integer(value.unwrap_or_default() as i64)
        } else {
            value.map_or(SqlValue::Null, SqlValue::Real)
        })
    }
}

// Both modes use the unmodified copy with the new source but the old target.
// Here the lower cut is always the initial snapshot and the only changes
// are amount updates. The users table stays at its initial position.
fn stage(raw: &Path, base: &Path) -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    db.execute("ATTACH ? AS raw", [raw.to_str().ok_or("raw path")?])?;
    db.execute("ATTACH ? AS dwh", [base.to_str().ok_or("managed path")?])?;
    let input = |table: &str| Address {
        database: "dwh".into(),
        table: table.into(),
    };
    let before = Stage::Before(&input("DEALS")).name();
    db.execute_batch(&format!(
        "CREATE TEMP VIEW {} AS SELECT BUYER_ID,TOTAL,DEALS FROM dwh.BUYER_TOTALS;
         CREATE TEMP TABLE {before} AS
            SELECT d.ID,d.BUYER_ID,d.AMOUNT,d.STATUS,d.VERSION,
                   strftime('%Y-%m-%dT%H:%M:%S.000000000Z',b.published_at,'unixepoch') AS INGESTED_AT
              FROM raw.DEALS d JOIN raw.BATCHES b ON b.source='raw.DEALS' AND b.batch_id=d._batch_id
             WHERE d._batch_id=1;
         CREATE TEMP TABLE {} AS
            SELECT ID FROM (SELECT * FROM {before}
                EXCEPT SELECT ID,BUYER_ID,AMOUNT,STATUS,VERSION,INGESTED_AT FROM dwh.DEALS);
         CREATE TEMP VIEW {} AS SELECT ID,VERSION,INGESTED_AT FROM dwh.USERS;
         CREATE TEMP TABLE {} (ID);",
        Stage::Old.name(),
        Stage::Changed(&input("DEALS")).name(),
        Stage::Before(&input("USERS")).name(),
        Stage::Changed(&input("USERS")).name(),
    ))?;
    Ok(db)
}

pub(super) fn observe(raw: &Path, base: &Path, plan: &Value, target: &mut Value) -> Result<()> {
    let db = stage(raw, base)?;
    observe_jobs(&db, plan, target)
}

// Before the branch, history already contains both batches but DEALS and
// BUYER_TOTALS still hold their initial states. All new pairs have batch 2.
pub(super) fn observe_history(
    base: &Path,
    managed: &Path,
    plan: &Value,
    target: &mut Value,
) -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute(
        "ATTACH ? AS initial",
        [base.to_str().ok_or("initial path")?],
    )?;
    db.execute("ATTACH ? AS dwh", [managed.to_str().ok_or("managed path")?])?;
    stage_history(&db, &plan["definition"]["address"]["table"])?;
    observe_jobs(&db, plan, target)
}

fn stage_history(db: &Connection, target: &Value) -> Result<()> {
    let input = |table: &str| Address {
        database: "dwh".into(),
        table: table.into(),
    };
    let users = input("USER_HISTORY");
    let states = input("DEAL_HISTORY");
    let deals = input("DEALS");
    let old = match target.as_str() {
        Some("DEALS") => "ID, VERSION, BUYER_ID, AMOUNT, STATUS FROM initial.DEALS",
        Some("BUYER_TOTALS") => "BUYER_ID, TOTAL, DEALS FROM initial.BUYER_TOTALS",
        _ => return Err("unexpected derived table".into()),
    };
    db.execute_batch(&format!(
        "CREATE TEMP VIEW {} AS SELECT {old};
         CREATE TEMP VIEW {} AS SELECT * FROM initial.USER_HISTORY;
         CREATE TEMP TABLE {} (id, revision);
         CREATE TEMP VIEW {} AS SELECT * FROM initial.DEAL_HISTORY WHERE BATCH_ID = 1;
         CREATE TEMP TABLE {} AS SELECT id, revision FROM initial.DEAL_HISTORY WHERE BATCH_ID = 2;
         CREATE TEMP VIEW {} AS SELECT * FROM initial.DEALS;
         CREATE TEMP TABLE {} AS SELECT id AS ID FROM initial.DEAL_HISTORY WHERE BATCH_ID = 2;",
        Stage::Old.name(),
        Stage::Before(&users).name(),
        Stage::Changed(&users).name(),
        Stage::Before(&states).name(),
        Stage::Changed(&states).name(),
        Stage::Before(&deals).name(),
        Stage::Changed(&deals).name(),
    ))?;
    Ok(())
}

#[test]
fn history_replay_distinguishes_state_keys_from_current_ids() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "ATTACH ':memory:' AS initial;
         CREATE TABLE initial.USER_HISTORY(id INTEGER NOT NULL, revision INTEGER NOT NULL);
         CREATE TABLE initial.DEAL_HISTORY(id INTEGER NOT NULL, revision INTEGER NOT NULL, BATCH_ID INTEGER);
         CREATE TABLE initial.DEALS(ID, VERSION, BUYER_ID, AMOUNT, STATUS);
         INSERT INTO initial.DEAL_HISTORY VALUES (17,10,1),(17,20,2);",
    )?;
    stage_history(&db, &json!("DEALS"))?;
    for (table, columns) in [
        ("USER_HISTORY", vec!["id", "revision"]),
        ("DEAL_HISTORY", vec!["id", "revision"]),
        ("DEALS", vec!["ID"]),
    ] {
        let changed = Stage::Changed(&Address {
            database: "dwh".into(),
            table: table.into(),
        })
        .name();
        let query = db.prepare(&format!("SELECT * FROM {changed}"))?;
        assert_eq!(query.column_names(), columns);
    }
    Ok(())
}

fn observe_jobs(db: &Connection, plan: &Value, target: &mut Value) -> Result<()> {
    let jobs: Vec<Job> = serde_json::from_value(plan["jobs"].clone())?;
    let reports = target["jobs"].as_array_mut().ok_or("missing job report")?;
    let (sums, counts) = replay(db, &jobs, reports)?;
    target["group_members"] = json!(sums);
    target["count_steps"] = json!(counts);
    Ok(())
}

fn replay(db: &Connection, jobs: &[Job], reports: &mut [Value]) -> Result<(i64, i64)> {
    assert_eq!(jobs.len(), reports.len());
    let sum = Steps::default();
    let count = Steps::default();
    let flags = FunctionFlags::SQLITE_UTF8;
    db.create_aggregate_function(
        c"sum",
        1,
        flags,
        Measure {
            count: false,
            steps: sum.clone(),
        },
    )?;
    for arity in [0, 1] {
        db.create_aggregate_function(
            c"count",
            arity,
            flags,
            Measure {
                count: true,
                steps: count.clone(),
            },
        )?;
    }
    let mut patch = None;
    for (job, report) in jobs.iter().zip(reports) {
        let candidate = matches!(job.role, JobRole::Candidates { .. });
        let sql = if let JobRole::Candidates { slot } = &job.role {
            let name = Stage::Candidates(slot.as_deref()).name();
            let columns = db
                .prepare(&job.sql)?
                .column_names()
                .iter()
                .map(|column| format!("\"{}\"", column.replace('"', "\"\"")))
                .collect::<Vec<_>>()
                .join(", ");
            db.execute(&format!("CREATE TEMP TABLE {name}({columns})"), [])?;
            format!("INSERT INTO temp.{name} {}", job.sql)
        } else {
            job.sql.clone()
        };
        let mut stmt = db.prepare(&sql)?;
        let rows = if candidate {
            i64::try_from(stmt.execute([])?)?
        } else {
            // Consume the entire projection so SQLite cannot prune measures.
            let mut rows = stmt.query([])?;
            let mut n = 0;
            while rows.next()?.is_some() {
                n += 1;
            }
            n
        };
        assert_eq!(rows, number(report, "rows")?, "replay {}", job.id);
        let sums = sum.0.swap(0, Relaxed);
        let counts = count.0.swap(0, Relaxed);
        report["replay"] = json!({
            "sum_steps":sums, "count_steps":counts,
            "vm_steps":stmt.get_status(StatementStatus::VmStep),
            "fullscan_steps":stmt.get_status(StatementStatus::FullscanStep),
        });
        if matches!(job.role, JobRole::Patch { batch: None }) {
            assert!(patch.replace((sums, counts)).is_none());
        }
    }
    patch.ok_or_else(|| "missing target patch".into())
}

#[test]
fn same_output_size_does_not_hide_unnecessary_aggregation() -> Result<()> {
    let restricted = format!(
        "WHERE buyer_id IN (SELECT * FROM {})",
        Stage::Candidates(Some("TOTAL")).name()
    );
    for (restriction, expected) in [(restricted.as_str(), 2), ("", 3)] {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE deals(buyer_id,amount);
             INSERT INTO deals VALUES(1,2),(1,3),(2,5);",
        )?;
        let jobs = [
            Job {
                id: "keys".into(),
                role: JobRole::Candidates {
                    slot: Some("TOTAL".into()),
                },
                sql: "SELECT 1 AS BUYER_ID".into(),
            },
            Job {
                id: "patch".into(),
                role: JobRole::Patch { batch: None },
                sql: format!(
                    "WITH totals AS MATERIALIZED
                (SELECT buyer_id, sum(amount), count(*) FROM deals {restriction} GROUP BY buyer_id)
               SELECT * FROM totals WHERE buyer_id=1"
                ),
            },
        ];
        let mut reports = [json!({"rows":1}), json!({"rows":1})];
        assert_eq!(replay(&db, &jobs, &mut reports)?, (expected, expected));
        assert!(number(&reports[1]["replay"], "vm_steps")? > 0);
    }
    Ok(())
}
