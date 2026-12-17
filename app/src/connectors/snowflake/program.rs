//! One Snowflake Scripting block per SQL API statement. The two executions
//! use the same expected revision. The first is rolled back for validation in
//! Rust. The second compares every count again before archiving and committing.
use std::fmt::Write;

pub(super) const ROLLED_BACK: &str = "stale: Snowflake writer advanced revision";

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
    ddl: Vec<String>,
    body: String,
    jobs: usize,
    totals: Option<[String; 5]>,
}

pub(super) struct Commit<'a> {
    pub(super) counters: &'a [u64],
    pub(super) archive: &'a str,
    pub(super) deadline: Option<u64>,
}

impl Program {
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
    pub(super) fn pair_check(&mut self, scope: super::PairScope, sql: &str) {
        let gated = scope != super::PairScope::Delivery;
        if gated {
            self.body.push_str("IF (tq_has_pairs) THEN\n");
        }
        writeln!(
            self.body,
            "SELECT MAX(example) INTO :tq_example FROM (
            SELECT TO_JSON(OBJECT_CONSTRUCT_KEEP_NULL(sample_row.*)) AS example
            FROM ({sql}) sample_row LIMIT 1
        );
        IF (tq_example IS NOT NULL) THEN
            ROLLBACK;
            RETURN 'check: pair ' || tq_example;
        END IF;"
        )
        .unwrap();
        if gated {
            self.body.push_str("END IF;\n");
        }
        self.job("0");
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

    pub(super) fn counts(
        &mut self,
        inserted: String,
        updated: String,
        deleted: String,
        written: String,
        rows_after: String,
    ) {
        self.totals = Some([inserted, updated, deleted, written, rows_after]);
    }

    /// The caller prepares all persistent objects on a closed schema. Temporary
    /// DDL must precede BEGIN TRANSACTION since it commits an open transaction.
    fn begin(&self, rev: u64, n: usize, lock: &'static str) -> Result<String, &'static str> {
        let mut sql = String::from(
            "DECLARE
tq_rejected EXCEPTION (-20001, 'TypeQL publication rejected');
tq_ok BOOLEAN;
tq_has_pairs BOOLEAN;
tq_example VARCHAR;
tq_written_at TIMESTAMP_TZ(9);
tq_ms NUMBER;
",
        );
        for i in 0..n {
            writeln!(sql, "tq_rows{i} NUMBER;").unwrap();
        }
        sql.push_str("BEGIN\n");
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
        writeln!(
            sql,
            "BEGIN TRANSACTION;
UPDATE {lock} SET REV=REV+1 WHERE REV={rev};
IF (COALESCE(SQLROWCOUNT, 0) <> 1) THEN
    ROLLBACK;
    RETURN '{ROLLED_BACK}';
END IF;
SELECT COUNT(*)=1 AND MAX(REV)={rev}+1 INTO :tq_ok FROM {lock};
IF (NOT tq_ok) THEN RAISE tq_rejected; END IF;"
        )
        .unwrap();
        Ok(sql)
    }

    pub(super) fn affected(&mut self, n: usize) {
        self.dml(format!(
            "IF (COALESCE(SQLROWCOUNT, 0) <> {n}) THEN RAISE tq_rejected; END IF"
        ));
    }

    /// Administrative changes share the refresh writer's CAS.
    /// They may not mint a refresh receipt or an entry in _TQ_RUNS.
    pub(super) fn server_transaction(&self, rev: u64) -> Result<String, &'static str> {
        self.commit(rev, "_TQ_LOCK")
    }

    /// Enqueueing the next request must not wait on a draft validation,
    /// invalidate it, or confer any right to write the publication tables.
    pub(super) fn queue_transaction(&self, rev: u64) -> Result<String, &'static str> {
        self.commit(rev, "_TQ_PUBLISH_LOCK")
    }

    fn commit(&self, rev: u64, lock: &'static str) -> Result<String, &'static str> {
        let mut sql = self.begin(rev, self.jobs, lock)?;
        sql.push_str(&self.body);
        sql.push_str("COMMIT;\nRETURN 'committed';\n");
        Ok(Self::finish(sql))
    }

    #[cfg(test)]
    pub(super) fn render(
        &self,
        rev: u64,
        plan_id: &str,
        jobs: usize,
        commit: Option<Commit<'_>>,
    ) -> Result<String, &'static str> {
        self.render_for_runs("_TQ_RUNS", rev, plan_id, jobs, commit)
    }

    pub(super) fn render_for_runs(
        &self,
        runs: &str,
        rev: u64,
        plan_id: &str,
        jobs: usize,
        commit: Option<Commit<'_>>,
    ) -> Result<String, &'static str> {
        if self.jobs != jobs {
            return Err("refresh: incomplete job accounting");
        }
        // For history the checked patch sizes already determine every
        // counter. Only a derived trial supplies separate write totals.
        let totals: &[String] = match (&self.totals, &commit) {
            (Some(t), _) => t,
            (None, Some(_)) => &[],
            _ => return Err("refresh: missing write counters"),
        };
        let n = jobs + totals.len();
        let mut sql = self.begin(rev, n, "_TQ_LOCK")?;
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
        for (i, expr) in totals.iter().enumerate() {
            writeln!(sql, "tq_rows{} := ({expr});", jobs + i).unwrap();
        }
        sql.push_str("tq_ms := DATE_PART(EPOCH_MILLISECOND, CURRENT_TIMESTAMP());\n");
        if let Some(commit) = commit {
            if commit.counters.len() != n {
                return Err("refresh: invalid publication counter count");
            }
            for (i, expected) in commit.counters.iter().enumerate() {
                writeln!(
                    sql,
                    "IF (COALESCE(tq_rows{i}, -1) <> {expected}) THEN RAISE tq_rejected; END IF;"
                )
                .unwrap();
            }
            writeln!(sql, "{};", commit.archive).unwrap();
            sql.push_str("IF (COALESCE(SQLROWCOUNT, 0) <> 1) THEN RAISE tq_rejected; END IF;\n");
            if let Some(limit) = commit.deadline {
                writeln!(sql, "IF (DATE_PART(EPOCH_SECOND, CURRENT_TIMESTAMP()) > {limit}) THEN RAISE tq_rejected; END IF;").unwrap();
            }
            sql.push_str("COMMIT;\nRETURN 'committed';\n");
        } else {
            let counts = (0..n)
                .map(|i| format!("tq_rows{i}"))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(
                sql,
                "ROLLBACK;\nRETURN TO_JSON(ARRAY_CONSTRUCT({counts}, tq_ms));"
            )
            .unwrap();
        }
        Ok(Self::finish(sql))
    }

    fn finish(mut sql: String) -> String {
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
    fn history_uses_only_job_counts_and_cannot_run_a_trial() {
        let mut p = Program::default();
        p.check("raw.D", "conflict", "SELECT 7 AS ID, 20 AS REV");
        p.job("SQLROWCOUNT");
        assert!(p.render(1, "id", 2, None).is_err());
        for counts in [&[0, 1][..], &[0], &[0, 1, 1, 0, 0, 1, 1]] {
            let result = p.render(
                1,
                "id",
                2,
                Some(Commit {
                    counters: counts,
                    archive: "INSERT INTO runs SELECT 1",
                    deadline: Some(200),
                }),
            );
            assert_eq!(result.is_ok(), counts.len() == 2);
        }
    }

    #[test]
    fn staging_and_counter_accounting_are_checked_before_execution() {
        let mut p = Program::default();
        p.ddl("CREATE TEMPORARY TABLE stage (N NUMBER)");
        p.require("SELECT COUNT(*)=0 FROM stage");
        p.dml("INSERT INTO stage SELECT 1");
        p.job("SQLROWCOUNT");
        p.counts(
            "1".into(),
            "0".into(),
            "0".into(),
            "1".into(),
            "(SELECT COUNT(*) FROM stage)".into(),
        );
        assert!(p.render(7, "id", 1, None).is_ok());
        assert!(p.render(7, "id", 2, None).is_err());
        for n in 5..=7 {
            let result = p.render(
                7,
                "id",
                1,
                Some(Commit {
                    counters: &vec![1; n],
                    archive: "INSERT INTO runs SELECT 1",
                    deadline: None,
                }),
            );
            assert_eq!(result.is_ok(), n == 6);
        }
        p.ddl("CREATE TABLE unsafe (N NUMBER)");
        assert!(p.render(7, "id", 1, None).is_err());
        assert!(p.server_transaction(8).is_err());
    }
}
