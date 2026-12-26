//! Run both binaries as a consumer would. The independent full calculation
//! only sees the published part of the raw input, never a managed table.
use crate::temp_project::TempProject;
use rusqlite::{params, types::Value, Connection};
use serde::Deserialize;
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output},
};
use typeql_protocol::refresh::{JobRole, RefreshPlan, RefreshReceipt};

#[derive(Clone, Copy, Debug)]
pub struct Deal(pub i64, pub i64, pub Option<i64>, pub &'static str);

pub struct Case {
    pub raw: Connection,
    pub dwh: Connection,
    project: TempProject,
}

#[derive(Deserialize)]
pub struct Run {
    pub plan: RefreshPlan,
    pub receipt: RefreshReceipt,
}

impl Run {
    pub fn candidates(&self, slot: Option<&str>) -> u64 {
        let job = self
            .plan
            .jobs
            .iter()
            .find(|job| {
                matches!(
                    &job.role, JobRole::Candidates { slot: name } if name.as_deref() == slot
                )
            })
            .unwrap_or_else(|| panic!("no candidate job for {slot:?}"));
        self.receipt
            .results
            .iter()
            .find(|r| r.id == job.id)
            .unwrap()
            .rows
    }

    pub fn position(&self, table: &str) -> u64 {
        self.receipt
            .positions
            .iter()
            .find(|p| p.address.table == table)
            .unwrap_or_else(|| panic!("no {table} in {:?}", self.receipt.positions))
            .version
    }
}

impl Case {
    pub(super) fn empty(source: &str) -> Self {
        let project = TempProject::new("typeql-refresh");
        let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        fs::write(
            project.join("typeql.json"),
            serde_json::json!({"library":sdk}).to_string(),
        )
        .unwrap();
        fs::write(
            project.join("scope.json"),
            r#"{"connection":"sqlite","role":"writer","policy":"all"}"#,
        )
        .unwrap();
        let raw = Connection::open(project.join("raw.db")).unwrap();
        let dwh = Connection::open(project.join("managed.db")).unwrap();
        let case = Self {
            raw,
            dwh,
            project,
        };
        case.revise(source);
        case
    }

    pub fn trace(&self, text: &str) {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.project.join("scenario.txt"))
            .unwrap();
        writeln!(file, "{text}").unwrap();
    }

    pub fn revise(&self, source: &str) {
        self.trace(source);
        fs::write(self.project.join("model.lua"), source).unwrap();
    }

    pub(super) fn invoke(&self, table: &str, flags: &[&str], failure: Option<&str>) -> Output {
        self.invoke_refresh(&format!("dwh.{table}"), flags, failure)
    }

    pub(super) fn invoke_refresh(
        &self,
        argument: &str,
        flags: &[&str],
        failure: Option<&str>,
    ) -> Output {
        let cli = Path::new(env!("CARGO_BIN_EXE_typeql-lsp"));
        let adapter = if failure.is_some() {
            cli.parent().unwrap().join("examples").join(format!(
                "refresh_sqlite_faults{}",
                std::env::consts::EXE_SUFFIX
            ))
        } else {
            Path::new(env!("CARGO_BIN_EXE_typeql-refresh-sqlite")).to_owned()
        };
        assert!(
            adapter.exists(),
            "build app --example refresh_sqlite_faults before these tests"
        );
        self.trace(&format!("refresh {argument} {flags:?} fail={failure:?}"));
        let mut cmd = Command::new(cli);
        cmd.current_dir(&self.project)
            .args(["refresh", argument, "--run"])
            .arg(adapter)
            .arg("--scope")
            .arg(self.project.join("scope.json"))
            .args(flags)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_EXPLORER_AUTOSTART", "0")
            .env("TYPEQL_EDITOR_BRIDGE", "0")
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_REFRESH_SCOPE")
            .env_remove("TYPEQL_REFRESH_BATCHES")
            .env_remove("TYPEQL_REFRESH_PAUSED_AT")
            // An inherited test setting must have no effect on the shipped executor.
            .env("TYPEQL_REFRESH_FAIL", failure.unwrap_or("before_prepare"))
            .env("TYPEQL_REFRESH_DELIVERY", "coordinated")
            .env("TYPEQL_REFRESH_SQLITE", self.project.join("managed.db"))
            .env("TYPEQL_REFRESH_RAW", self.project.join("raw.db"));
        if failure == Some("after_commit_timeout") {
            cmd.env("TYPEQL_REFRESH_ADAPTER_TIMEOUT_SECONDS", "3");
        }
        cmd.output().unwrap()
    }

    pub fn reject(&self, table: &str, failure: Option<&str>) -> String {
        let output = self.invoke(table, &[], failure);
        assert!(
            !output.status.success(),
            "unexpected success for {table} {failure:?}"
        );
        format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    }

    pub fn preview(&self, table: &str) -> RefreshPlan {
        let output = self.invoke(table, &["--plan"], None);
        assert!(output.status.success(), "{table}: {output:?}");
        let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(result["receipt"].is_null());
        serde_json::from_value(result["plan"].clone()).unwrap()
    }

    pub fn run(&self, table: &str, flags: &[&str]) -> Run {
        let output = self.invoke(table, flags, None);
        assert!(output.status.success(), "{table}: {output:?}");
        let run: Run = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|e| panic!("{table}: {e}: {output:?}"));
        let count = self
            .dwh
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| {
                r.get::<_, u64>(0)
            })
            .unwrap();
        assert_eq!(run.receipt.counters.rows_after, count, "{table}");
        run
    }

    pub fn check_deals(&self) {
        self.compare(
            "DEALS",
            DEAL_COLUMNS,
            1,
            &format!("SELECT {DEAL_COLUMNS} FROM live_deals"),
        );
    }

    pub fn check_totals(&self) {
        self.compare(
            "BUYER_TOTALS",
            "BUYER_ID,TOTAL,DEALS",
            1,
            "SELECT BUYER_ID,SUM(AMOUNT),COUNT(*) FROM live_deals
             WHERE STATUS='paid' AND BUYER_ID IS NOT NULL GROUP BY BUYER_ID",
        );
    }

    // Compare every key and every slot, including SQLite storage classes and
    // NULL. A missing row on either side is a distinct case from an empty slot.
    pub fn compare(&self, table: &str, columns: &str, keys: usize, oracle: &str) {
        let order = if keys == 2 { "1,2" } else { "1" };
        let expected = rows(&self.raw, &format!("{oracle} ORDER BY {order}"));
        self.assert_rows(table, columns, keys, &expected);
    }

    pub(super) fn assert_rows(
        &self,
        table: &str,
        columns: &str,
        keys: usize,
        expected: &[Vec<Value>],
    ) {
        let order = if keys == 2 { "1,2" } else { "1" };
        let actual = rows(
            &self.dwh,
            &format!("SELECT {columns} FROM {table} ORDER BY {order}"),
        );
        for i in 0..actual.len().max(expected.len()) {
            if actual.get(i) != expected.get(i)
                || (i > 0 && actual[i - 1][..keys] == actual[i][..keys])
            {
                let diff = format!(
                    "first divergence in {table}({columns}) row {i}: expected {:?}, actual {:?}",
                    expected.get(i),
                    actual.get(i)
                );
                self.trace(&diff);
                panic!("{diff}");
            }
        }
    }
}

pub fn rows(db: &Connection, sql: &str) -> Vec<Vec<Value>> {
    let mut stmt = db.prepare(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    let width = stmt.column_count();
    stmt.query_map([], |row| {
        (0..width).map(|i| row.get::<_, Value>(i)).collect()
    })
    .unwrap()
    .collect::<rusqlite::Result<_>>()
    .unwrap()
}

use super::revisioned::producer::{self, Field};
pub(super) const USER_COLUMNS: &str = "ID,VERSION";
pub(super) const DEAL_COLUMNS: &str = "ID,BUYER_ID,AMOUNT,STATUS,VERSION";

// The published live states of version 1. Every later row of the same key
// hides them, whether it is live or deleted.
pub(super) fn live(database: &str, table: &str, cut: &str) -> String {
    let published = format!(
        "JOIN {database}.BATCHES b ON b.source='raw.{table}' AND b.batch_id=d._batch_id"
    );
    format!(
        "SELECT s.*, 1 AS VERSION FROM {database}.{table}_V1 s
         JOIN {database}.BATCHES p ON p.source='raw.{table}' AND p.batch_id=s._batch_id
         WHERE s._batch_id<={cut} AND NOT EXISTS (
            SELECT 1 FROM {database}.{table} d {published}
            WHERE d._batch_id<={cut} AND d.id=s.id AND d.revision>s.revision)"
    )
}

impl Case {
    pub fn new(source: &str) -> Self {
        let c = Self::empty(source);
        producer::registry(&c.raw);
        c.family("USERS", &[]);
        c.family("DEALS", producer::DEAL);
        c
    }
    /// An input table with one live version and the oracle of its current facts.
    pub fn family(&self, table: &str, fields: &[Field]) {
        producer::family(&self.raw, table, &[(1, fields)]);
        self.raw
            .execute_batch(&format!(
                "CREATE TEMP VIEW live_{table} AS {};",
                live("main", table, "9223372036854775807")
            ))
            .unwrap();
    }
    /// Declare the documents of one version of an existing input.
    pub fn format(&self, table: &str, version: i64, fields: &[Field]) {
        producer::format(&self.raw, table, version, &[("id", "INTEGER")], fields);
    }
    /// Deals of a model that stores the number of the buyer in `buyer_id`.
    pub fn deals_by_number(&self) {
        let [_, amount, status] = producer::DEAL else {
            unreachable!()
        };
        let buyer = ("BUYER_ID", "INTEGER", "buyer_id");
        self.format("DEALS", 1, &[buyer, *amount, *status]);
    }
    pub fn users(&self, ids: std::ops::RangeInclusive<i64>) {
        for id in ids {
            self.raw
                .execute("INSERT INTO USERS_V1(_batch_id,id) VALUES(1,?)", [id])
                .unwrap();
        }
        self.publish("USERS", 1, false);
        self.run("USERS", &[]);
        self.compare(
            "USERS",
            USER_COLUMNS,
            1,
            &format!("SELECT {USER_COLUMNS} FROM live_users"),
        );
    }
    pub fn stage(&self, batch: u64, deals: &[Deal]) {
        let tx = self.raw.unchecked_transaction().unwrap();
        for &Deal(id, buyer, amount, status) in deals {
            tx.execute(
                "INSERT INTO DEALS_V1(_batch_id,id,BUYER_ID,AMOUNT,STATUS) VALUES(?,?,?,?,?)",
                params![batch, id, buyer, amount, status],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    pub fn delete(&self, table: &str, batch: u64, id: i64) {
        self.raw
            .execute(
                &format!("INSERT INTO {table}_DELETED(_batch_id,id) VALUES(?,?)"),
                params![batch, id],
            )
            .unwrap();
    }
    pub fn draft(&self, table: &str, batch: u64, breaking: bool) {
        producer::manifest(&self.raw, table, batch as i64, breaking);
    }
    pub fn publish(&self, table: &str, batch: u64, breaking: bool) {
        self.draft(table, batch, breaking);
        self.run(&format!("{table}_HISTORY"), &[]);
    }
    pub fn ingest(&self, batch: u64, breaking: bool, deals: &[Deal]) -> Run {
        self.stage(batch, deals);
        self.publish("DEALS", batch, breaking);
        let run = self.run("DEALS", &[]);
        self.check_deals();
        run
    }
}

#[test]
fn refresh_reads_its_pinned_history_even_if_publication_advances_before_execution() {
    use std::process::Stdio;
    use typeql_protocol::refresh::{AdapterRequest, AdapterResponse};

    let c = super::initial();
    c.stage(2, &[Deal(17, 7, Some(41), "paid")]);
    c.publish("DEALS", 2, false);
    let planned = c.preview("DEALS");
    let expected = rows(
        &c.raw,
        &format!("SELECT {DEAL_COLUMNS} FROM live_deals ORDER BY ID"),
    );

    c.delete("DEALS", 3, 17);
    c.stage(3, &[Deal(44, 9, Some(22), "paid")]);
    c.publish("DEALS", 3, false);
    let adapter = Path::new(env!("CARGO_BIN_EXE_typeql-lsp"))
        .parent()
        .unwrap()
        .join("examples")
        .join(format!("refresh_sqlite{}", std::env::consts::EXE_SUFFIX));
    let mut child = Command::new(adapter)
        .env(
            "TYPEQL_REFRESH_SCOPE",
            serde_json::to_string(&planned.request.scope).unwrap(),
        )
        .env("TYPEQL_REFRESH_DELIVERY", "coordinated")
        .env("TYPEQL_REFRESH_SQLITE", c.project.join("managed.db"))
        .env("TYPEQL_REFRESH_RAW", c.project.join("raw.db"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    serde_json::to_writer(
        child.stdin.take().unwrap(),
        &AdapterRequest::Execute(planned),
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    let response: AdapterResponse = serde_json::from_slice(&output.stdout).unwrap();
    assert!(
        matches!(response, AdapterResponse::Published(_)),
        "{response:?}"
    );
    assert_eq!(
        rows(
            &c.dwh,
            &format!("SELECT {DEAL_COLUMNS} FROM DEALS ORDER BY ID")
        ),
        expected
    );
    assert_eq!(c.run("DEALS", &[]).position("DEALS_HISTORY"), 3);
    c.check_deals();
}

#[test]
fn revisions_continue_across_live_and_deleted_rows_in_one_delivery() {
    let c = super::initial();
    c.delete("DEALS", 2, 17);
    c.stage(
        2,
        &[Deal(17, 7, Some(1), "paid"), Deal(18, 7, None, "pending")],
    );
    c.publish("DEALS", 2, false);
    c.run("DEALS", &[]);
    c.check_deals();
    use rusqlite::types::Value::Integer;
    assert_eq!(
        rows(
            &c.dwh,
            "SELECT id,revision FROM DEALS_HISTORY WHERE BATCH_ID=2 ORDER BY id,revision"
        ),
        [
            [Integer(17), Integer(2)],
            [Integer(17), Integer(3)],
            [Integer(18), Integer(2)]
        ]
    );
}
