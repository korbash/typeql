//! Compare explicitly selected refresh modes against the same SQLite inputs.
//! See docs/materialization-refresh-benchmarks.md.
#[path = "support/history.rs"]
mod history;
#[path = "support/measure_history.rs"]
mod measure_history;
#[path = "support/refresh.rs"]
mod refresh;
#[path = "support/refresh_replay.rs"]
mod replay;

use rusqlite::Connection;
use serde_json::{json, Value};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const DEALS: i64 = 10_000;
const GROUPS: i64 = 100;
const RUNS: usize = 3;
const DELTAS: [Case; 4] = [Case::Empty, Case::Small, Case::Mass, Case::Skew];
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Case {
    Empty,
    Small,
    Mass,
    Skew,
}

impl Case {
    fn changed(self) -> i64 {
        match self {
            Self::Empty => 0,
            Self::Mass => DEALS,
            _ => 1,
        }
    }

    fn buyer(self, id: i64) -> i64 {
        // Keep 10 observations in each cold group. ID 1 always hits the hot group.
        if self == Self::Skew {
            let hot = DEALS - (GROUPS - 1) * 10;
            if id <= hot {
                1
            } else {
                2 + (id - hot - 1) / 10
            }
        } else {
            1 + (id - 1) % GROUPS
        }
    }
}

struct Project {
    root: PathBuf,
    cli: PathBuf,
    adapter: PathBuf,
}

impl Project {
    fn new(model: String) -> Result<Self> {
        let examples = env::current_exe()?.parent().unwrap().to_path_buf();
        let executable = |name| format!("{name}{}", env::consts::EXE_SUFFIX);
        let cli = examples.parent().unwrap().join(executable("typeql-lsp"));
        let adapter = examples.join(executable("refresh_sqlite"));
        if !cli.is_file() || !adapter.is_file() {
            return Err("build typeql-lsp and refresh_sqlite with the same profile first".into());
        }
        let root = env::temp_dir().join(format!("typeql-measure-refresh-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root)?;
        let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        fs::write(root.join("typeql.json"), json!({"library":sdk}).to_string())?;
        fs::write(root.join("model.lua"), model)?;
        fs::write(
            root.join("scope.json"),
            r#"{"connection":"sqlite","role":"writer","policy":"all"}"#,
        )?;
        Ok(Self { root, cli, adapter })
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.cli);
        cmd.current_dir(&self.root)
            .env("TYPEQL_SELECTED_LAUNCHER", "measure_refresh")
            .env("TYPEQL_EXPLORER_AUTOSTART", "0")
            .env("TYPEQL_EDITOR_BRIDGE", "0")
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_STORE_FILE")
            .env_remove("TYPEQL_REFRESH_SCHEMA_APPROVALS")
            .env_remove("TYPEQL_REFRESH_SCOPE")
            .env_remove("TYPEQL_REFRESH_PAUSED_AT")
            .env_remove("TYPEQL_REFRESH_FAIL")
            .env("TYPEQL_REFRESH_DELIVERY", "coordinated")
            .env_remove("TYPEQL_REFRESH_BATCHES");
        cmd
    }

    fn apply(&self, raw: &Path, managed: &Path, target: &str, full: bool) -> Result<Value> {
        let mut cmd = self.command();
        cmd.args(["refresh", target, "--run"])
            .arg(&self.adapter)
            .args(["--scope", "scope.json"])
            .env("TYPEQL_REFRESH_RAW", raw)
            .env("TYPEQL_REFRESH_SQLITE", managed);
        if full {
            cmd.arg("--full");
        }
        let start = Instant::now();
        let out = cmd.output()?;
        let wall = start.elapsed().as_micros();
        if !out.status.success() {
            return Err(format!("{target}: {}", String::from_utf8_lossy(&out.stderr)).into());
        }
        let mut result: Value = serde_json::from_slice(&out.stdout)?;
        result["wall_us"] = json!(wall);
        Ok(result)
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        if self
            .command()
            .args(["owner", "stop"])
            .output()
            .is_ok_and(|out| out.status.success())
        {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

// SQLite dbstat counts actual record payload including keys and SQLite headers.
// Compare with the pre-run payload so the initial population is excluded.
fn journal(db: &Connection, table: &str) -> Result<(i64, i64)> {
    let name = format!("{table}_CHANGES");
    Ok(db.query_row(
        &format!("SELECT (SELECT COUNT(*) FROM {name}), SUM(payload) FROM dbstat WHERE lower(name) = lower(?)"),
        [name],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?)
}

fn number(value: &Value, field: &str) -> Result<i64> {
    value[field]
        .as_i64()
        .ok_or_else(|| format!("missing {field} in CLI output").into())
}

fn summary(db: &Connection, table: &str, before: (i64, i64), output: &Value) -> Result<Value> {
    let receipt = &output["receipt"];
    let mut sql_us = 0;
    let mut candidates = std::collections::BTreeMap::new();
    let mut jobs = vec![];
    for job in output["plan"]["jobs"].as_array().ok_or("missing jobs")? {
        let result = receipt["results"]
            .as_array()
            .ok_or("missing results")?
            .iter()
            .find(|r| r["id"] == job["id"])
            .ok_or("missing SQL job result")?;
        let rows = number(result, "rows")?;
        let elapsed = number(result, "duration_us")?;
        sql_us += elapsed;
        if let Some(keys) = job["role"].get("candidates") {
            candidates.insert(keys["slot"].as_str().unwrap_or("domain"), rows);
        }
        jobs.push(json!({"id":job["id"],"role":job["role"],"rows":rows,"sql_us":elapsed}));
    }
    let (rows, bytes) = journal(db, table)?;
    Ok(json!({
        "version":number(&receipt["publication"], "version")?,
        "action":output["plan"]["action"],"planning_us":number(output,"planning_us")?,
        "sql_us":sql_us, "wall_us":number(output, "wall_us")?,
        "candidates":candidates,"jobs":jobs,"counters":receipt["counters"],
        "journal_rows":rows-before.0, "journal_payload_bytes":bytes-before.1,
    }))
}

// Verify the published result and the independent replay outside the timed run.
fn verify_aggregates(case: Case, full: bool, result: &mut Value) -> Result<()> {
    let changed = case.changed().min(GROUPS);
    assert_eq!(result["journal_rows"], changed);
    assert_eq!(result["counters"]["rows_after"], GROUPS);
    let groups = if full {
        assert_eq!(result["action"], "full");
        number(&result["counters"], "rows_after")?
    } else {
        assert_eq!(result["action"], "incremental");
        assert_eq!(result["candidates"]["TOTAL"], changed);
        assert_eq!(result["candidates"]["DEALS"], 0);
        assert_eq!(result["candidates"]["domain"], 0);
        number(&result["candidates"], "TOTAL")?
    };
    let expected = if full || case == Case::Mass {
        DEALS
    } else if case == Case::Skew {
        DEALS - (GROUPS - 1) * 10
    } else {
        changed * (DEALS / GROUPS)
    };
    assert_eq!(
        result["group_members"], expected,
        "SUM steps for {case:?} full={full}"
    );
    assert_eq!(
        result["count_steps"],
        if full { DEALS } else { 0 },
        "COUNT steps for {case:?} full={full}"
    );
    result["groups_compared"] = json!(groups);
    Ok(())
}

fn main() -> Result<()> {
    match env::args().skip(1).collect::<Vec<_>>().as_slice() {
        _ if env::args().len() == 1 || env::args().skip(1).eq(["--history".to_owned()]) => series(
            refresh::model(),
            DELTAS.into_iter(),
            measure_history::measure,
        ),
        _ => Err("usage: measure_refresh [--history]".into()),
    }
}

fn series(
    model: String,
    cases: impl Iterator<Item = Case> + Clone,
    measure: fn(&Project, Case, usize) -> Result<()>,
) -> Result<()> {
    let project = Project::new(model)?;
    for run in 1..=RUNS {
        for case in cases.clone() {
            measure(&project, case, run)?;
        }
    }
    Ok(())
}

#[test]
fn journal_payload_excludes_index_pages() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE totals_changes(version INTEGER, key INTEGER);
                      INSERT INTO totals_changes VALUES(1,1);",
    )?;
    let before = journal(&db, "TOTALS")?;
    assert_eq!(before.0, 1);
    assert!(before.1 > 0);
    db.execute_batch("CREATE UNIQUE INDEX by_key ON totals_changes(key);")?;
    assert_eq!(journal(&db, "TOTALS")?, before);
    Ok(())
}
