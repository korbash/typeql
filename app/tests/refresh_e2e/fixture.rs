//! Run both binaries as a consumer would. The independent full calculation
//! only sees the published part of the raw input, never a managed table.
use crate::temp_project::TempProject;
use rusqlite::{params, types::Value, Connection};
use serde::Deserialize;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use typeql_protocol::refresh::{JobRole, RefreshPlan, RefreshReceipt};

use super::example;

pub(super) const USER_COLUMNS: &str = "ID,VERSION,INGESTED_AT";
pub(super) const DEAL_COLUMNS: &str = "ID,BUYER_ID,AMOUNT,STATUS,VERSION,INGESTED_AT";

// Derive the first accepted update from *all* published batches, before
// restricting the latest state to the most recent snapshot. An earlier delete
// or a publication with a smaller wall-clock time cannot supply the timestamp.
pub(super) fn deliveries(database: &str, table: &str) -> String {
    format!(
        "SELECT d.*, CASE WHEN d._op='update' THEN
             strftime('%Y-%m-%dT%H:%M:%S.000000000Z', first_value(b.published_at) OVER (
                 PARTITION BY d.ID ORDER BY d._op='update' DESC, d._batch_id, d._seq
             ), 'unixepoch') END AS INGESTED_AT
         FROM {database}.{table} d JOIN {database}.BATCHES b ON b.batch_id=d._batch_id
         WHERE b.source='raw.{table}'"
    )
}

#[derive(Clone, Copy, Debug)]
pub struct Deal(pub i64, pub i64, pub Option<i64>, pub &'static str);

pub struct Case {
    pub raw: Connection,
    pub dwh: Connection,
    pub max_batches: Option<u64>,
    pub schema_approvals: Option<PathBuf>,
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
            max_batches: None,
            schema_approvals: None,
        };
        case.revise(source);
        case
    }

    pub fn new(source: &str) -> Self {
        let case = Self::empty(source);
        let raw = &case.raw;
        example::raw_schema(raw).unwrap();
        // Full state = latest operation per id since the most recent snapshot.
        // Rank *after* joining the registry, so a hidden event cannot win.
        for table in ["USERS", "DEALS"] {
            let published = deliveries("main", table);
            raw.execute_batch(&format!(
                "CREATE TEMP VIEW live_{table} AS
                   WITH history AS (
                     SELECT d.*, row_number() OVER (
                         PARTITION BY ID ORDER BY _batch_id DESC, _seq DESC) AS priority
                     FROM ({published}) d WHERE _batch_id >= (
                         SELECT max(batch_id) FROM BATCHES
                         WHERE source='raw.{table}' AND kind='snapshot'))
                   SELECT * FROM history WHERE priority=1 AND _op='update';"
            ))
            .unwrap();
        }
        case
    }

    // TempProject keeps this trace, the model and both DBs on a failing run.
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

    pub fn enable_schemas(&self) {
        self.raw
            .execute_batch(
                "ALTER TABLE BATCHES ADD COLUMN schema_version INTEGER DEFAULT 1;
                 CREATE TABLE SCHEMAS(source TEXT, schema_version INTEGER, input_table TEXT,
                     columns TEXT, layout TEXT, PRIMARY KEY(source, schema_version));",
            )
            .unwrap();
    }

    // The supplier freezes the entire physical layout at registration,
    // including service and unused columns. A rowid alias is non-null even
    // when table_xinfo omits the flag and has no separate primary key index.
    pub fn register_schema(&self, source: &str, version: u64, input_table: &str, columns: &str) {
        self.trace(&format!(
            "schema {source} {version} {input_table} {columns}"
        ));
        let inserted = self
            .raw
            .execute(
                r#"INSERT INTO SCHEMAS(source, schema_version, input_table, columns, layout)
               SELECT ?1, ?2, ?3, ?4, json_group_object(name, json_object(
                   'type', type, 'nullable', json(CASE WHEN "notnull" OR
                       (pk=1 AND type='INTEGER' AND NOT EXISTS (
                           SELECT 1 FROM pragma_index_list(?3) WHERE origin='pk'
                       )) THEN 'false' ELSE 'true' END)))
               FROM pragma_table_xinfo(?3) HAVING count(*) > 0"#,
                params![source, version, input_table, columns],
            )
            .unwrap();
        assert_eq!(inserted, 1, "missing input table {input_table}");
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
        let adapter = cli
            .parent()
            .unwrap()
            .join("examples")
            .join(format!("refresh_sqlite{}", std::env::consts::EXE_SUFFIX));
        assert!(
            adapter.exists(),
            "build app --example refresh_sqlite before these tests"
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
            .env_remove("TYPEQL_REFRESH_MAX_BATCHES")
            .env_remove("TYPEQL_REFRESH_PAUSED_AT")
            .env_remove("TYPEQL_REFRESH_SCHEMA_APPROVALS")
            .env_remove("TYPEQL_REFRESH_FAIL")
            .env("TYPEQL_REFRESH_DELIVERY", "coordinated")
            .env("TYPEQL_REFRESH_SQLITE", self.project.join("managed.db"))
            .env("TYPEQL_REFRESH_RAW", self.project.join("raw.db"));
        if let Some(point) = failure {
            cmd.env("TYPEQL_REFRESH_FAIL", point);
        }
        if let Some(limit) = self.max_batches {
            cmd.env("TYPEQL_REFRESH_MAX_BATCHES", limit.to_string());
        }
        if let Some(path) = &self.schema_approvals {
            cmd.env("TYPEQL_REFRESH_SCHEMA_APPROVALS", path);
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

    pub fn users(&self, ids: std::ops::RangeInclusive<i64>) {
        for (i, id) in ids.enumerate() {
            self.raw
                .execute(
                    "INSERT INTO USERS(_batch_id,_seq,_op,ID) VALUES(1,?,'update',?)",
                    params![i + 1, id],
                )
                .unwrap();
        }
        self.publish("USERS", 1, "snapshot", false);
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
        for (i, &Deal(id, buyer, amount, status)) in deals.iter().enumerate() {
            tx.execute(
                "INSERT INTO DEALS(_batch_id,_seq,_op,ID,BUYER_ID,AMOUNT,STATUS)
                 VALUES(?,?,'update',?,?,?,?)",
                params![batch, i + 1, id, buyer, amount, status],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }

    pub fn publish(&self, table: &str, id: u64, kind: &str, breaking: bool) {
        self.trace(&format!(
            "publish {table} batch={id} {kind} breaking={breaking}"
        ));
        self.raw
            .execute(
                &format!(
                    "INSERT INTO BATCHES(source,batch_id,kind,breaking,rows,published_at)
                 SELECT 'raw.{table}',?1,?2,?3,COUNT(*),1700000000+?1
                 FROM {table} WHERE _batch_id=?1"
                ),
                params![id, kind, breaking],
            )
            .unwrap();
    }

    pub fn ingest(&self, batch: u64, kind: &str, breaking: bool, rows: &[Deal]) -> Run {
        self.stage(batch, rows);
        self.publish("DEALS", batch, kind, breaking);
        let run = self.run("DEALS", &[]);
        assert_eq!(run.position("DEALS"), batch);
        self.check_deals();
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
