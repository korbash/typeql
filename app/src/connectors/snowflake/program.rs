//! One Snowflake Scripting block per SQL API statement.
use std::fmt::Write;

pub(super) const QUEUE_CHANGED: &str = "queue_changed";

pub(super) fn lit(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "''"))
}

pub(super) fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

// Compiler jobs are SELECT fragments. Do not let a malformed job terminate
// one statement of the generated block or comment out the following guard.
pub(super) fn one_query(sql: &str) -> bool {
    if !matches!(sql.split_whitespace().next(), Some("SELECT" | "WITH")) {
        return false;
    }
    let mut bytes = sql.bytes().peekable();
    let mut depth = 0usize;
    while let Some(c) = bytes.next() {
        match c {
            b'\'' | b'"' => loop {
                match bytes.next() {
                    Some(q) if q == c => {
                        if bytes.next_if_eq(&q).is_none() {
                            break;
                        }
                    }
                    Some(b'\\') if c == b'\'' => {
                        bytes.next();
                    }
                    Some(_) => (),
                    None => return false,
                }
            },
            b'(' => depth += 1,
            b')' if depth > 0 => depth -= 1,
            b')' | b';' | 0 => return false,
            b'-' if bytes.peek() == Some(&b'-') => return false,
            b'/' if matches!(bytes.peek(), Some(b'/' | b'*')) => return false,
            b'$' if bytes.peek() == Some(&b'$') => return false,
            _ => (),
        }
    }
    depth == 0
}

#[derive(Default)]
pub(super) struct Program {
    /// Server-clock bounds on entering the block and authorizing COMMIT.
    pub(super) window_ms: Option<(u64, u64)>,
    ddl: Vec<String>,
    body: String,
    commit_guard: Option<String>,
    view_checks: Vec<String>,
    jobs: usize,
    totals: bool,
}

use typeql_protocol::refresh::{Action, JobRole, RefreshPlan, SingleRow};

pub(super) enum Accounting<'a> {
    History(&'a [u64]),
    Derived(&'a RefreshPlan, u64),
}

/// Transaction-side counterpart of RefreshPlan::accept for derived jobs.
/// Only unsigned counters from this block enter the archived receipt. The
/// consumer verifies the exact receipt again on replay.
fn accounting(plan: &RefreshPlan, before: u64) -> Result<String, &'static str> {
    let n = plan.jobs.len();
    let [ins, upd, del, written, after] = std::array::from_fn(|i| format!("tq_rows{}", n + i));
    let mut checks: Vec<_> = (0..n + 5)
        .map(|i| format!("tq_rows{i} BETWEEN 0 AND {}", u64::MAX))
        .collect();
    checks.extend([
        format!("{del} <= {before}"),
        format!("{after} = {before} - {del} + {ins}"),
        format!("{upd} <= {before} - {del}"),
        format!("{written} <= {after}"),
        format!("{upd} + {ins} <= {written}"),
    ]);
    if plan.definition.key.is_empty() && !plan.definition.view {
        checks.push(format!("{before} <= 1 AND ({ins}=0 OR {del}=0)"));
        checks.push(if plan.definition.single_row == Some(SingleRow::Required) {
            format!("{after}=1")
        } else {
            format!("{after}<=1")
        });
    }
    checks.push(match plan.action {
        Action::Verify => format!("{written}=0 AND {del}=0"),
        Action::Incremental if plan.migration.added.is_empty() => format!("{written}={ins}+{upd}"),
        Action::Initial | Action::Reset | Action::Full | Action::Incremental => {
            format!("{written}={after}")
        }
        _ => return Err("invalid derived action"),
    });
    let changes = format!("({ins}+{del})");
    let mut capacity = vec!["0".to_owned()];
    for (i, job) in plan.jobs.iter().enumerate() {
        let rows = format!("tq_rows{i}");
        match &job.role {
            JobRole::Check => checks.push(format!("{rows}=0")),
            JobRole::Patch { batch: None } => checks.push(format!("{rows}={written}+{del}")),
            JobRole::Candidates { slot: None } => {
                let op = if plan.migration.membership { "=" } else { "<=" };
                checks.push(format!(
                    "{rows} >= {changes} AND {rows} {op} {before}+{ins}"
                ));
            }
            JobRole::Candidates { slot: Some(slot) } => {
                checks.push(format!("{changes} <= {}", u64::MAX));
                if plan.migration.backfill.contains(slot) {
                    checks.push(format!("{rows}={after}"));
                    if !plan.migration.added.contains(slot) {
                        capacity.push(format!("({rows}-{ins})"));
                    }
                } else if plan.migration.membership {
                    capacity.push(rows);
                } else {
                    checks.push(format!("{rows} >= {changes}"));
                    capacity.push(format!("({rows}-{changes})"));
                }
            }
            _ => return Err("invalid derived job"),
        }
    }
    if plan.action == Action::Incremental && !plan.definition.key.is_empty() {
        checks.push(format!("{upd} <= {}", capacity.join("+")));
    }
    Ok(checks.join(" AND "))
}

pub(super) struct Commit<'a> {
    pub(super) counters: Accounting<'a>,
    pub(super) archive: &'a str,
    pub(super) deadline: Option<u64>,
}

impl Program {
    // Bind before the scripting block becomes a single quoted literal.
    pub(super) fn bind_tables(&mut self, db: &super::Db) -> super::Result<()> {
        if db.named_slot().is_some() {
            if let Some(routes) = &db.inline {
                for check in &mut self.view_checks {
                    *check = routes.guard(check)?;
                }
            }
            for text in self.ddl.iter_mut().chain([&mut self.body]) {
                if let std::borrow::Cow::Owned(bound) = db.routed(text)? {
                    *text = bound;
                }
            }
        }
        Ok(())
    }

    pub(super) fn ddl(&mut self, sql: impl Into<String>) {
        self.ddl.push(sql.into());
    }

    pub(super) fn dml(&mut self, sql: impl Into<String>) {
        writeln!(self.body, "{};", sql.into()).unwrap();
    }

    pub(super) fn require(&mut self, expr: impl Into<String>) {
        // Snowflake rejects SELECT <scalar subquery> INTO :variable (001138).
        // Scripting assignment accepts both scalar subqueries and literals.
        writeln!(
            self.body,
            "tq_ok := COALESCE(({}), FALSE);
IF (NOT tq_ok) THEN RAISE tq_rejected; END IF;",
            expr.into()
        )
        .unwrap();
    }

    pub(super) fn contract(&mut self, expr: impl Into<String>) {
        self.guard(
            &expr.into(),
            "check: stage=validation reason=contract_violation",
        );
    }

    /// Leave with a reportable refusal instead of an exception. The message
    /// must start with a prefix that `execute::check_failure` reports.
    pub(super) fn guard(&mut self, expr: &str, message: &str) {
        writeln!(
            self.body,
            "tq_ok := COALESCE(({expr}), FALSE);
IF (NOT tq_ok) THEN
    ROLLBACK;
    RETURN {};
END IF;",
            lit(message)
        )
        .unwrap();
    }

    pub(super) fn check_views(&mut self, checks: &[super::Address]) {
        self.view_checks.extend(checks.iter().map(super::table));
    }

    pub(super) fn job(&mut self, rows: impl Into<String>) {
        let n = self.jobs;
        self.jobs += 1;
        let expr = rows.into();
        if expr == "SQLROWCOUNT" {
            // A subsequent non-DML statement can clear SQLROWCOUNT.
            writeln!(self.body, "tq_rows{n} := SQLROWCOUNT;").unwrap();
        } else {
            writeln!(self.body, "tq_rows{n} := ({expr});").unwrap();
        }
    }

    /// Pair jobs only return typed key and delivery fields. Truncating the
    /// serialized witness would lose long IDs or cut through JSON escapes.
    pub(super) fn pair_check(&mut self, sql: &str) {
        self.row_guard("pair", sql);
        self.job("0");
    }

    /// Refuse the transaction and return the first row of `sql`. Such guards
    /// of the adapter are not jobs of a plan.
    pub(super) fn row_guard(&mut self, kind: &str, sql: &str) {
        writeln!(
            self.body,
            "SELECT MAX(example) INTO :tq_example FROM (
            SELECT TO_JSON(OBJECT_CONSTRUCT_KEEP_NULL(sample_row.*)) AS example
            FROM ({sql}) sample_row LIMIT 1
        );
        IF (tq_example IS NOT NULL) THEN
            ROLLBACK;
            RETURN 'check: {kind} ' || tq_example;
        END IF;"
        )
        .unwrap();
    }

    /// Return one bounded violation from the compiler's diagnostic projection.
    /// No customer data is part of a thrown exception or a driver log.
    pub(super) fn check(&mut self, source: &str, id: &str, sql: &str) {
        let label = lit(&format!("check: {source} {id} "));
        writeln!(
            self.body,
            "SELECT MAX(example) INTO :tq_example FROM (
                SELECT LEFT(TO_JSON(OBJECT_CONSTRUCT_KEEP_NULL(sample_row.*)), 768) AS example
                FROM ({sql}) sample_row LIMIT 1
            );
            IF (tq_example IS NOT NULL) THEN
                ROLLBACK;
                RETURN LEFT({label}, 192) || tq_example;
            END IF;"
        )
        .unwrap();
        self.job("0");
    }

    pub(super) fn unchanged(&mut self, before: u64) {
        self.totals = true;
        for (i, total) in [0, 0, 0, 0, before].into_iter().enumerate() {
            self.dml(format!("tq_rows{} := {total}", self.jobs + i));
        }
    }

    /// One scan over staged after-images, independent of target size.
    pub(super) fn patch_counts(&mut self, patch: &str, changed: &str, before: u64) {
        self.totals = true;
        let [ins, upd, del, written, after] =
            std::array::from_fn(|i| format!("tq_rows{}", self.jobs + i));
        self.dml(format!(
            "SELECT COUNT(CASE WHEN NOT WAS_PRESENT AND IS_PRESENT THEN 1 END),
            COUNT(CASE WHEN WAS_PRESENT AND IS_PRESENT AND ({changed}) THEN 1 END),
            COUNT(CASE WHEN WAS_PRESENT AND NOT IS_PRESENT THEN 1 END),
            COUNT(CASE WHEN IS_PRESENT THEN 1 END)
            INTO :{ins}, :{upd}, :{del}, :{written} FROM {patch} p"
        ));
        self.dml(format!("{after} := {before} + {ins} - {del}"));
    }
    /// The caller prepares all persistent objects on a closed schema. Temporary
    /// DDL must precede BEGIN TRANSACTION since it commits an open transaction.
    fn begin(&self, n: usize) -> Result<String, &'static str> {
        if self.commit_guard.is_some() {
            return Err("missing Snowflake commit admission");
        }
        let mut sql = String::from(
            "DECLARE
tq_rejected EXCEPTION (-20001, 'TypeQL publication rejected');
tq_ok BOOLEAN;
tq_example VARCHAR;
tq_state_hash VARCHAR;
tq_written_at TIMESTAMP_TZ(9);
tq_ms NUMBER;
",
        );
        for i in 0..n {
            writeln!(sql, "tq_rows{i} NUMBER;").unwrap();
        }
        sql.push_str("BEGIN\n");
        // Staging is part of execution, not transit. A late submission
        // must not even begin staging, and no transaction is open here.
        if let Some((start, _)) = self.window_ms {
            writeln!(sql, "IF (DATE_PART(EPOCH_MILLISECOND, CURRENT_TIMESTAMP()) > {start}) THEN RETURN 'refresh: stage=admission reason=start_window_expired'; END IF;").unwrap();
        }
        for ddl in &self.ddl {
            if ![
                "CREATE TEMPORARY TABLE ",
                "CREATE TEMPORARY VIEW ",
                "CREATE TEMP TABLE ",
            ]
            .iter()
            .any(|prefix| ddl.starts_with(prefix))
            {
                return Err("refresh: unsupported staging DDL");
            }
            writeln!(sql, "{ddl};").unwrap();
        }
        if let Some((_, limit)) = self.window_ms.filter(|_| !self.ddl.is_empty()) {
            writeln!(sql, "IF (DATE_PART(EPOCH_MILLISECOND, CURRENT_TIMESTAMP()) > {limit}) THEN RETURN 'refresh: stage=staging reason=execution_window_expired'; END IF;").unwrap();
        }
        sql.push_str("BEGIN TRANSACTION;\n");
        Ok(sql)
    }

    pub(super) fn queue_transaction(&self, rev: u64) -> Result<String, &'static str> {
        let mut sql = self.begin(self.jobs)?;
        let lock = "_TQ_PUBLISH_LOCK";
        writeln!(
            sql,
            "UPDATE {lock} SET REV=REV+1 WHERE REV={rev};
IF (COALESCE(SQLROWCOUNT, 0) <> 1) THEN
    ROLLBACK;
    RETURN '{QUEUE_CHANGED}';
END IF;
SELECT COUNT(*)=1 AND MAX(REV)={rev}+1 INTO :tq_ok FROM {lock};
IF (NOT tq_ok) THEN RAISE tq_rejected; END IF;"
        )
        .unwrap();
        Ok(self.commit(sql))
    }

    // A real write, not a SELECT followed by an assumed exclusive right.
    // The owner creates exactly one row. All named-slot publications and
    // all administrative transitions take this lock in the same order.
    pub(super) fn serialize(&mut self) {
        self.dml("UPDATE _TQ_FENCE SET REV=REV+1");
        self.affected(1);
    }

    /// Before generating any target work, move the complete admission
    /// sequence (fence, CAS, log) to the publication boundary.
    /// No transaction can return success without executing that sequence.
    pub(super) fn defer_admission(&mut self) -> Result<(), &'static str> {
        if self.jobs != 0
            || !self.ddl.is_empty()
            || self.commit_guard.is_some()
            || self.body.is_empty()
        {
            return Err("invalid Snowflake admission sequence");
        }
        self.commit_guard = Some(std::mem::take(&mut self.body));
        Ok(())
    }

    pub(super) fn admit(&mut self) {
        if let Some(guard) = self.commit_guard.take() {
            self.body.push_str(&guard);
        }
    }

    pub(super) fn affected(&mut self, n: usize) {
        self.dml(format!(
            "IF (COALESCE(SQLROWCOUNT, 0) <> {n}) THEN RAISE tq_rejected; END IF"
        ));
    }

    pub(super) fn server_transaction(&self) -> Result<String, &'static str> {
        Ok(self.commit(self.begin(self.jobs)?))
    }

    fn commit(&self, mut sql: String) -> String {
        sql.push_str(&self.body);
        self.finish(sql)
    }

    pub(super) fn render_for_runs(
        &self,
        runs: &str,
        plan_id: &str,
        jobs: usize,
        commit: Commit<'_>,
    ) -> Result<String, &'static str> {
        if self.jobs != jobs {
            return Err("refresh: incomplete job accounting");
        }
        let n = jobs + if self.totals { 5 } else { 0 };
        let mut sql = self.begin(n)?;
        // A refresh can append several deliveries in separate statements.
        // All rows written by this one publication have the same timestamp.
        sql.push_str("tq_written_at := CURRENT_TIMESTAMP();\n");
        writeln!(
            sql,
            "SELECT COUNT(*)=0 INTO :tq_ok FROM {runs} WHERE PLAN_ID={};
IF (NOT tq_ok) THEN RAISE tq_rejected; END IF;",
            lit(plan_id)
        )
        .unwrap();
        sql.push_str(&self.body);
        match commit.counters {
            Accounting::History(counters) if !self.totals && counters.len() == jobs => {
                for (i, expected) in counters.iter().enumerate() {
                    writeln!(sql,"IF (COALESCE(tq_rows{i}, -1) <> {expected}) THEN RAISE tq_rejected; END IF;").unwrap();
                }
            }
            Accounting::Derived(plan, before) if self.totals && plan.jobs.len() == jobs => {
                let guard = accounting(plan, before)?;
                writeln!(
                    sql,
                    "IF (NOT COALESCE(({guard}), FALSE)) THEN RAISE tq_rejected; END IF;"
                )
                .unwrap();
            }
            _ => return Err("refresh: invalid publication counter count"),
        }
        sql.push_str("tq_ms := DATE_PART(EPOCH_MILLISECOND, CURRENT_TIMESTAMP());\n");
        writeln!(sql, "{};", commit.archive).unwrap();
        sql.push_str("IF (COALESCE(SQLROWCOUNT, 0) <> 1) THEN RAISE tq_rejected; END IF;\n");
        for relation in &self.view_checks {
            writeln!(sql,"tq_ok := (SELECT COUNT(*)=0 FROM (SELECT 1 FROM {relation} LIMIT 1));\nIF (NOT COALESCE(tq_ok,FALSE)) THEN ROLLBACK; RETURN 'check: read_contracts view'; END IF;").unwrap();
        }
        if let Some(limit) = commit.deadline {
            writeln!(sql, "IF (DATE_PART(EPOCH_SECOND, CURRENT_TIMESTAMP()) > {limit}) THEN ROLLBACK; RETURN 'stale: stage=commit reason=freshness_expired'; END IF;").unwrap();
        }
        Ok(self.finish(sql))
    }

    fn finish(&self, mut sql: String) -> String {
        // Never extend the interval during which a lost reply fences a writer.
        if let Some((_, limit)) = self.window_ms {
            writeln!(sql, "IF (DATE_PART(EPOCH_MILLISECOND, CURRENT_TIMESTAMP()) > {limit}) THEN ROLLBACK; RETURN 'refresh: stage=commit reason=execution_window_expired'; END IF;").unwrap();
        }
        sql.push_str("COMMIT;\nRETURN 'committed';\n");
        sql.push_str("EXCEPTION WHEN OTHER THEN ROLLBACK; RAISE;\nEND;");
        // Quote the whole anonymous block. A dollar-quoted delimiter could
        // appear in generated literals or metadata such as an archived plan.
        format!("EXECUTE IMMEDIATE {}", lit(&sql))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_statement_even_with_quoted_punctuation() {
        assert!(one_query(
            r#"WITH "a;b" AS (SELECT 'x;''$$') SELECT * FROM "a;b""#
        ));
        assert!(one_query(r#"SELECT 'a\'b;--' FROM "c""def""#));
        for sql in [
            "SELECT 1; COMMIT",
            "SELECT '",
            "SELECT 1 --",
            "SELECT (1",
            "SELECT 1) /*",
            "SELECT $$;$$",
            "DELETE FROM A",
        ] {
            assert!(!one_query(sql));
        }
        assert_eq!(lit("a'b\\c"), "'a''b\\\\c'");
        assert_eq!(quote("a\"z"), "\"a\"\"z\"");
    }
    #[test]
    fn admission_precedes_wide_staging_and_the_commit_deadline_still_fences_writes() {
        let mut p = Program::default();
        p.window_ms = Some((10_500, 70_500));
        for n in 0..96 {
            p.ddl(format!("CREATE TEMPORARY TABLE work_{n} (x INT)"));
        }
        p.contract("TRUE");
        p.dml("INSERT INTO work_95 VALUES (1)");
        let block = p.server_transaction().unwrap();
        let pos = |text| block.find(text).unwrap();
        assert!(pos("> 10500") < pos("CREATE TEMPORARY TABLE work_0"));
        assert!(pos("start_window_expired") < pos("CREATE TEMPORARY TABLE work_0"));
        assert!(pos("CREATE TEMPORARY TABLE work_95") < pos("stage=staging"));
        assert!(pos("stage=staging") < pos("BEGIN TRANSACTION"));
        assert!(pos("contract_violation") < pos("INSERT INTO work_95"));
        assert!(pos("INSERT INTO work_95") < pos("stage=commit"));
        assert!(pos("stage=commit") < pos("COMMIT;"));
        assert_eq!(block.matches("> 70500").count(), 2);
    }

    #[test]
    fn history_uses_only_job_counts_and_cannot_run_a_trial() {
        let mut p = Program::default();
        p.check("raw.D", "conflict", "SELECT 7 AS ID, 20 AS REV");
        p.job("SQLROWCOUNT");
        for counts in [&[0, 1][..], &[0], &[0, 1, 1, 0, 0, 1, 1]] {
            let result = p.render_for_runs(
                "runs",
                "id",
                2,
                Commit {
                    counters: Accounting::History(counts),
                    archive: "INSERT INTO runs SELECT 1",
                    deadline: Some(200),
                },
            );
            assert_eq!(result.is_ok(), counts.len() == 2);
        }
    }

    #[test]
    fn derived_guard_agrees_with_protocol_on_initial_accounting() {
        let (plan, mut receipt) = super::super::inputs::tests::publication();
        let db = rusqlite::Connection::open_in_memory().unwrap();
        let guard = accounting(&plan, 0).unwrap();
        let sql=format!("SELECT {guard} FROM (SELECT ?1 tq_rows0, ?2 tq_rows1, ?3 tq_rows2, ?4 tq_rows3, ?5 tq_rows4, ?6 tq_rows5)");
        let mut query = db.prepare(&sql).unwrap();
        for mask in 0..729u64 {
            let [patch, ins, upd, del, written, after] =
                std::array::from_fn(|i| (mask / 3u64.pow(i as u32)) % 3);
            receipt.results[0].rows = patch;
            receipt.counters.inserted = ins;
            receipt.counters.updated = upd;
            receipt.counters.deleted = del;
            receipt.counters.written = written;
            receipt.counters.rows_after = after;
            let accepted: bool = query
                .query_row([patch, ins, upd, del, written, after], |r| r.get(0))
                .unwrap();
            assert_eq!(accepted, plan.accept(&receipt).is_ok(), "{mask}");
        }
    }

    #[test]
    fn staging_and_counter_accounting_are_checked_before_execution() {
        let (plan, _) = super::super::inputs::tests::publication();
        let mut p = Program::default();
        p.ddl("CREATE TEMPORARY TABLE stage (N NUMBER)");
        p.require("SELECT COUNT(*)=0 FROM stage");
        p.dml("INSERT INTO stage SELECT 1");
        p.job("SQLROWCOUNT");
        let render = |p: &Program, n| {
            p.render_for_runs(
                "runs",
                "id",
                n,
                Commit {
                    counters: Accounting::Derived(&plan, 0),
                    archive: "INSERT INTO runs SELECT 1",
                    deadline: None,
                },
            )
        };
        assert!(render(&p, 1).is_err());
        p.patch_counts("stage", "TRUE", 0);
        let sql = render(&p, 1).unwrap();
        assert_eq!(sql.matches("INSERT INTO stage").count(), 1);
        assert!(sql.contains("INTO :tq_rows1, :tq_rows2, :tq_rows3, :tq_rows4"));
        assert!(render(&p, 2).is_err());
        p.ddl("CREATE TABLE unsafe (N NUMBER)");
        assert!(render(&p, 1).is_err());
        assert!(p.server_transaction().is_err());
    }
}
