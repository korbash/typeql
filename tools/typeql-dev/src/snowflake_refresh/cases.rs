use super::*;

const USERS: &str = "dwh.USER_HISTORY";
const HISTORY: &str = "dwh.DEAL_HISTORY";
const TOTALS: &str = "dwh.BUYER_TOTALS";
const RELEASE: &str = "--verify-release";

const FIRST: &str = "VALUES
 (1,17,1,7,100,'pending'),(1,18,1,7,40,'paid'),(1,19,1,8,50,'paid'),
 (1,20,1,9,60,'paid'),(1,21,1,10,5,'cancelled'),
 (1,22,1,11,20,'paid'),(1,23,1,11,40,'paid')";
const SECOND: &str = "VALUES
 (2,17,2,7,100,'paid'),(2,19,2,8,50,'refunded'),(2,20,2,9,70,'paid'),
 (2,21,2,10,9,'cancelled'),(2,22,2,11,30,'paid'),(2,23,2,11,30,'paid')";

// The reference reads supplier rows only. Identical repeats retain the
// earliest delivery. A tombstone participates in MAX before the live filter.
const REFERENCE: &str = r#"
WITH raw_states AS (
 SELECT "_batch_id" b,"id","revision",1 v,BUYER_ID,AMOUNT,STATUS,NULL::DECFLOAT DISCOUNT FROM IN_DEALS_11
 UNION ALL SELECT "_batch_id","id","revision",1,BUYER_ID,PRICE,STATUS,NULL FROM IN_DEALS_21
 UNION ALL SELECT "_batch_id","id","revision",2,BUYER_ID,AMOUNT,STATUS,DISCOUNT FROM IN_DEALS_12
 UNION ALL SELECT "_batch_id","id","revision",NULL,NULL,NULL,NULL,NULL FROM IN_DEALS_10
), states AS (
 SELECT MIN(b) BATCH_ID, "id", "revision", v VERSION, BUYER_ID, AMOUNT, STATUS, DISCOUNT
 FROM raw_states WHERE b <= @cut GROUP BY ALL
), latest AS (SELECT "id", MAX("revision") "revision" FROM states GROUP BY "id"),
live AS (
 SELECT "id" ID,VERSION,BUYER_ID,AMOUNT,STATUS,DISCOUNT FROM states JOIN latest USING("id","revision")
 WHERE VERSION IS NOT NULL
), totals AS (
 SELECT BUYER_ID,SUM(AMOUNT) TOTAL,COUNT(*) DEALS FROM live WHERE STATUS='paid' GROUP BY BUYER_ID
)
"#;

fn comparison(cut: u64, table: &str, fields: &str, reference: &str) -> String {
    // MINUS alone collapses duplicates. Group by every value and compare
    // the multiplicity in both directions, including all-null measures.
    format!(
        "{}, actual AS (SELECT {fields},COUNT(*) n FROM {table} GROUP BY ALL),
        expected AS (SELECT {fields},COUNT(*) n FROM ({reference}) GROUP BY ALL)
        SELECT IFF(NOT EXISTS(SELECT * FROM actual MINUS SELECT * FROM expected)
         AND NOT EXISTS(SELECT * FROM expected MINUS SELECT * FROM actual),1,0)",
        REFERENCE.replace("@cut", &cut.to_string())
    )
}

impl Suite {
    pub(super) fn execute(&mut self, tail: bool) -> Result<()> {
        self.prepare()?;
        eprintln!("R9 START snapshot");
        self.batch(
            "IN_USERS",
            1,
            &[
                (10, ""),
                (
                    11,
                    "SELECT 1,column1,
           TO_TIMESTAMP_TZ('2026-01-01T10:00:00.000000001+00:00'),'u'||column1
           FROM VALUES (7),(8),(9),(10),(11),(12)",
                ),
            ],
        )?;
        self.apply(USERS, &[])?;
        self.apply("dwh.LIVE_USERS", &[])?;
        let initial = if tail {
            self.migration_prefix()?
        } else {
            self.full_prefix()?
        };
        self.temporal()?;
        self.migration()?;
        self.release()?;
        self.reset(&initial)?;
        self.producer()?;
        Ok(())
    }

    // Standalone regression, never evidence of a complete R9 run. Supply
    // both active cuts in their final layout and catch up to batch 11
    // through empty deltas. Keep the same release, reset and producer tests.
    fn migration_prefix(&self) -> Result<Value> {
        eprintln!("R9 START migration_prefix");
        self.batch("IN_DEALS", 1, &[(10, ""), (21, FIRST), (12, "")])?;
        let initial = self.apply(HISTORY, &[])?;
        self.batch(
            "IN_DEALS",
            2,
            &[(12, "VALUES (2,24,1,12,NULL,'paid',0)"), (21, SECOND)],
        )?;
        for n in 3..=11 {
            self.batch("IN_DEALS", n, &[(10, "")])?;
        }
        let receipt = self.apply(HISTORY, &[])?;
        require(
            receipt["receipt"]["positions"][0]["version"] == 11,
            "prefix_position",
        )?;
        self.materialize(11)?;
        eprintln!("R9 PASS migration_prefix");
        Ok(initial)
    }

    fn full_prefix(&self) -> Result<Value> {
        self.batch("IN_DEALS", 1, &[(10, ""), (11, FIRST), (12, "")])?;
        self.reject_corrupt_snapshot()?;
        // A supplier guarantee belongs to the accepted history. The
        // freshness limit is enforced by a derived consumer of that cut.
        let mut ingest = self.refresh(HISTORY, &[])?;
        ingest.env("TYPEQL_REFRESH_SOURCE_LAG_SECONDS", "86401");
        let initial = self.invoke(ingest, 0)?;
        require(
            initial["plan"]["definition"]["max_lag"] == 86400,
            "source_guarantee",
        )?;
        let path = self.dir.join("model.lua");
        let original = fs::read_to_string(&path)?;
        let restricted = original.replace(
            "table = \"DEAL_IDS\",",
            "table = \"DEAL_IDS\", max_lag = tq.hours(24),",
        );
        fs::write(&path, restricted)?;
        self.rejected(self.refresh("dwh.DEAL_IDS", &[])?, Rejection::Lag)?;
        fs::write(&path, original)?;
        let batch = &initial["plan"]["request"]["discovery"]["history"]["batches"][0];
        let epoch = self
            .scalar(
                r#"SELECT DATE_PART(epoch_second,PUBLISHED_AT)
            FROM "DEAL_HISTORY__typeql_batches" WHERE BATCH_ID=1"#,
            )?
            .parse::<u64>()?;
        require(
            batch["published_at"] == epoch && batch["published_at_nanos"] == 123456789,
            "exact_publication",
        )?;
        self.assertion(
            "published_nanoseconds",
            r#"(SELECT DATE_PART(epoch_nanosecond,PUBLISHED_AT)
            FROM "DEAL_HISTORY__typeql_batches" WHERE BATCH_ID=1)
            =(SELECT DISTINCT DATE_PART(epoch_nanosecond,PUBLISHED_AT)
              FROM BATCHES WHERE SOURCE LIKE '%.IN_DEALS' AND BATCH_ID=1)
            AND (SELECT DISTINCT DATE_PART(nanosecond,PUBLISHED_AT)
              FROM BATCHES WHERE SOURCE LIKE '%.IN_DEALS' AND BATCH_ID=1)=123456789"#,
        )?;
        self.materialize(1)?;
        self.sql(
            "CREATE TABLE UNTOUCHED AS SELECT UPDATED_AT FROM BUYER_TOTALS WHERE BUYER_ID=11",
        )?;
        self.delta()?;
        self.variants()?;
        self.exact_numbers()?;
        Ok(initial)
    }

    fn reject_corrupt_snapshot(&self) -> Result<()> {
        eprintln!("R9 START rejected_snapshot");
        let source = format!("SOURCE='{}.IN_DEALS'", self.schema);
        self.sql(&format!(
            "CREATE TABLE PART AS SELECT * FROM BATCHES WHERE {source} AND VERSION=2"
        ))?;
        self.publish(&format!("DELETE FROM BATCHES WHERE {source} AND VERSION=2"))?;
        self.rejected(self.refresh(HISTORY, &[])?, Rejection::Registry)?;
        self.publish("INSERT INTO BATCHES SELECT * FROM PART")?;
        for (invalid, valid) in [
            ("SCHEMA_VERSION=12", "SCHEMA_VERSION=11"),
            (
                "CONTENT_HASH=REPEAT('0',64)",
                "CONTENT_HASH=(SELECT DIGEST FROM SAVED_DIGEST)",
            ),
        ] {
            if invalid.starts_with("CONTENT_HASH") {
                self.sql(&format!("CREATE TABLE SAVED_DIGEST AS SELECT CONTENT_HASH DIGEST FROM BATCHES WHERE {source} AND VERSION=1"))?;
            }
            self.publish(&format!(
                "UPDATE BATCHES SET {invalid} WHERE {source} AND VERSION=1"
            ))?;
            self.rejected(self.refresh(HISTORY, &[])?, Rejection::Registry)?;
            self.publish(&format!(
                "UPDATE BATCHES SET {valid} WHERE {source} AND VERSION=1"
            ))?;
        }
        let mut changed = self.refresh(HISTORY, &[])?;
        changed.env("TYPEQL_R9_MODE", "changed_check");
        self.rejected(changed, Rejection::ChangedInput)?;
        require(self.dir.join("mutated").exists(), "check_input")?;
        self.concurrent_input(HISTORY)?;
        eprintln!("R9 PASS rejected_snapshot");
        Ok(())
    }

    fn materialize(&self, cut: u64) -> Result<Value> {
        self.apply("dwh.DEAL_IDS", &[])?;
        self.apply("dwh.DEALS", &[])?;
        let report = self.apply(TOTALS, &[])?;
        self.compare(cut)?;
        Ok(report)
    }

    fn compare(&self, cut: u64) -> Result<()> {
        for (name, fields, reference) in [
            (
                "DEAL_HISTORY",
                r#""id","revision",VERSION,BUYER_ID,AMOUNT,STATUS,DISCOUNT,BATCH_ID"#,
                "SELECT * FROM states",
            ),
            ("DEAL_IDS", "ID", r#"SELECT DISTINCT "id" ID FROM states"#),
            (
                "DEALS",
                "ID,VERSION,BUYER_ID,AMOUNT,STATUS,DISCOUNT",
                "SELECT * FROM live",
            ),
            (
                "BUYER_TOTALS",
                "BUYER_ID,TOTAL,DEALS",
                "SELECT * FROM totals",
            ),
        ] {
            require(
                self.scalar(&comparison(cut, name, fields, reference))? == "1",
                name,
            )?;
            eprintln!("R9 PASS {name}_cut_{cut}");
        }
        Ok(())
    }

    fn delta(&self) -> Result<()> {
        eprintln!("R9 START schema_change");
        // Parts arrive in reverse order. A third, empty delivery waits
        // behind this cut. Neither STOP nor its preview may change state.
        self.batch(
            "IN_DEALS",
            2,
            &[(12, "VALUES (2,24,1,12,NULL,'paid',0)"), (21, SECOND)],
        )?;
        self.batch("IN_DEALS", 3, &[(10, "")])?;
        let limited = |args: &[&str]| -> Result<Command> {
            let mut command = self.refresh(HISTORY, args)?;
            command.env("TYPEQL_REFRESH_MAX_BATCHES", "1");
            Ok(command)
        };
        let preview = self.unchanged(limited(&["--plan"])?, 0)?;
        let change = &preview["plan"]["schema_changes"][0];
        require(change["decision"] == "stop", "expected_stop")?;
        let id = change["id"].as_str().ok_or("missing change")?;
        require(
            id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid_change",
        )?;
        self.publish("INSERT INTO _TQ_APPROVALS SELECT REPEAT('0',64)")?;
        self.rejected(limited(&[])?, Rejection::Stop)?;
        self.publish(&format!(
            "DELETE FROM _TQ_APPROVALS; INSERT INTO _TQ_APPROVALS VALUES('{id}')"
        ))?;
        // Simulate a DML failure while appending the archive. Existing
        // rows remain valid and the failed cut must remain invisible.
        self.sql("ALTER TABLE _TQ_RUNS ADD COLUMN FAIL_COMMIT NUMBER")?;
        self.publish("UPDATE _TQ_RUNS SET FAIL_COMMIT=1")?;
        self.sql("ALTER TABLE _TQ_RUNS ALTER COLUMN FAIL_COMMIT SET NOT NULL")?;
        self.rejected(limited(&[])?, Rejection::BeforeCommit)?;
        self.sql("ALTER TABLE _TQ_RUNS DROP COLUMN FAIL_COMMIT")?;
        let mut lost = limited(&[])?;
        lost.env("TYPEQL_R9_MODE", "lost");
        let second = self.invoke(lost, 3)?;
        require(self.dir.join("lost").exists(), "lost_response")?;
        require(
            second["plan"]["request"]["discovery"]["available_through"] == 3
                && second["receipt"]["positions"][0]["version"] == 2
                && second["plan"]["schema_changes"][0]["decision"] == "confirmed",
            "prefix",
        )?;
        let totals = self.materialize(2)?;
        let counters = &totals["receipt"]["counters"];
        require(
            totals["plan"]["action"] == "incremental"
                && counters["inserted"] == 1
                && counters["updated"] == 2
                && counters["deleted"] == 1,
            "delta_counts",
        )?;
        self.assertion("two_cuts","(SELECT COUNT(*) FROM BUYER_TOTALS WHERE
           (BUYER_ID=7 AND TOTAL=140 AND DEALS=2) OR (BUYER_ID=9 AND TOTAL=70 AND DEALS=1)
           OR (BUYER_ID=11 AND TOTAL=60 AND DEALS=2) OR (BUYER_ID=12 AND TOTAL IS NULL AND DEALS=1))=4
           AND (SELECT UPDATED_AT FROM UNTOUCHED)=(SELECT UPDATED_AT FROM BUYER_TOTALS WHERE BUYER_ID=11)")?;
        self.assertion("journal_counts","(SELECT COUNT_IF(NOT WAS_PRESENT AND IS_PRESENT)=1
           AND COUNT_IF(WAS_PRESENT AND IS_PRESENT)=2 AND COUNT_IF(WAS_PRESENT AND NOT IS_PRESENT)=1
           FROM BUYER_TOTALS_CHANGES WHERE VERSION=(SELECT MAX(VERSION) FROM BUYER_TOTALS_CHANGES))")?;
        let full = self.apply(TOTALS, &["--full"])?;
        for key in ["inserted", "updated", "deleted"] {
            require(full["receipt"]["counters"][key] == 0, "full_delta")?;
        }
        self.compare(2)?;
        let empty = self.apply(HISTORY, &[])?;
        require(
            empty["receipt"]["positions"][0]["version"] == 3
                && empty["receipt"]["counters"]["inserted"] == 0,
            "empty_delivery",
        )?;
        self.recover(HISTORY, &second)?;
        self.compare(3)?;
        eprintln!("R9 PASS continuation");
        Ok(())
    }

    fn variants(&self) -> Result<()> {
        eprintln!("R9 START variants");
        for (n, parts) in [
            (
                4,
                vec![
                    (21, "VALUES (4,17,3,9,100,'paid'), (4,17,10,7,100,'paid')"),
                    (10, "VALUES (4,31,20)"),
                ],
            ),
            (
                5,
                vec![
                    (12, "VALUES (5,17,15,7,100,'paid',5)"),
                    (21, "VALUES (5,31,10,7,50,'paid')"),
                ],
            ),
            (6, vec![(10, "VALUES (6,17,20)")]),
            (7, vec![(12, "VALUES (7,17,18,7,100,'paid',0)")]),
            (8, vec![(21, "VALUES (8,17,25,7,100,'paid')")]),
            (9, vec![(10, "VALUES (9,17,20)")]),
        ] {
            self.batch("IN_DEALS", n, &parts)?;
            self.apply(HISTORY, &[])?;
            self.materialize(n)?;
        }
        self.batch("IN_DEALS", 10, &[(12, "VALUES (10,17,15,7,100,'paid',6)")])?;
        self.rejected(self.refresh(HISTORY, &[])?, Rejection::RevisionConflict)?;
        self.publish(
            "DELETE FROM BATCHES WHERE BATCH_ID=10; DELETE FROM IN_DEALS_12 WHERE \"_batch_id\"=10",
        )?;
        eprintln!("R9 PASS variants");
        Ok(())
    }

    fn exact_numbers(&self) -> Result<()> {
        eprintln!("R9 START numeric_order");
        const A: &str = "12345678901234567890123456789012345678";
        const B: &str = "12345678901234567890123456789012345679";
        self.batch(
            "IN_DEALS",
            10,
            &[(
                21,
                &format!(
                    "SELECT 10,9007199254740992,{A},7,'{A}'::DECFLOAT,'pending'
            UNION ALL SELECT 10,9007199254740993,1,9,'1'::DECFLOAT,'pending'"
                ),
            )],
        )?;
        self.apply(HISTORY, &[])?;
        self.materialize(10)?;
        self.batch(
            "IN_DEALS",
            11,
            &[(
                21,
                &format!(
                    "SELECT 11,9007199254740992,{B},7,'{B}'::DECFLOAT,'pending'
            UNION ALL SELECT 11,9007199254740993,2,9,'2'::DECFLOAT,'pending'"
                ),
            )],
        )?;
        let receipt = self.apply(HISTORY, &[])?;
        self.apply("dwh.DEAL_IDS", &[])?;
        self.race()?;
        self.apply(TOTALS, &[])?;
        self.recover(HISTORY, &receipt)?;
        self.compare(11)?;
        self.assertion("exact_journal",&format!(r#"
            (SELECT COUNT(*) FROM DEALS_CHANGES WHERE "old_AMOUNT"='{A}'::DECFLOAT
               AND "new_AMOUNT"='{B}'::DECFLOAT AND "key_ID"=9007199254740992)=1
            AND (SELECT COUNT(*) FROM DEAL_HISTORY WHERE "id"=9007199254740992 AND "revision" IN ({A},{B}))=2"#))
    }

    fn race(&self) -> Result<()> {
        let start = |flags: &[&str]| -> Result<_> {
            Ok(self
                .refresh("dwh.DEALS", flags)?
                .env("TYPEQL_R9_MODE", "race")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?)
        };
        let before = self
            .scalar("SELECT COUNT(*) FROM _TQ_RUNS")?
            .parse::<u64>()?;
        let first = start(&[])?;
        let second = start(&["--full"]);
        let a = first.wait_with_output()?;
        let b = second?.wait_with_output()?;
        let (winner, loser, won, lost) = if a.status.success() {
            (a, b, "delta", "full")
        } else {
            (b, a, "full", "delta")
        };
        require(
            winner.status.success() && loser.status.code() == Some(1),
            "writer_race",
        )?;
        let accepted: Value = serde_json::from_slice(&winner.stdout)?;
        let sent: Value = serde_json::from_slice(&fs::read(self.dir.join(won))?)?;
        let bytes = fs::read(self.dir.join(lost))?;
        let rejected: Value = serde_json::from_slice(&bytes)?;
        let diagnostics = String::from_utf8_lossy(&loser.stderr);
        let winner_id = attempted(&String::from_utf8_lossy(&winner.stderr))
            .ok_or("missing winner")?
            .to_owned();
        let loser_id = attempted(&diagnostics).ok_or("missing loser")?;
        let previous = &sent["execute"]["request"]["discovery"]["previous"]["publication"];
        require(
            previous.is_object()
                && winner_id != loser_id
                && sent["execute"] == accepted["plan"]
                && accepted["receipt"]["plan_id"] == winner_id
                && accepted["receipt"]["predecessor"] == *previous
                && rejected["execute"]["request"]["discovery"]["previous"]["publication"]
                    == *previous
                && rejected["execute"]["plan_id"] == loser_id,
            "race_predecessor",
        )?;
        require(
            diagnostics.contains("stale: Snowflake")
                || Rejection::BeforeCommit.matches(&loser.stdout, &diagnostics),
            "unexpected_race_failure",
        )?;
        // A lost response alone proves nothing about the losing plan.
        // Replay its exact bytes after the winner, require a stale cut and
        // confirm that even this forced replay left all data unchanged.
        let prior = self.state(0)?;
        let mut retry = Command::new(env::current_exe()?);
        for (name, value) in self.refresh("dwh.DEALS", &[])?.get_envs() {
            if let Some(value) = value {
                retry.env(name, value);
            }
        }
        let mut child = retry
            .current_dir(&self.dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let sent = child.stdin.take().unwrap().write_all(&bytes);
        let output = child.wait_with_output()?;
        sent?;
        let response: Value = serde_json::from_slice(&output.stdout)?;
        require(
            response["error"]
                .as_str()
                .is_some_and(|s| s.starts_with("stale: Snowflake"))
                && self.state(0)? == prior,
            "stale_race_retry",
        )?;
        self.recover("dwh.DEALS", &accepted)?;
        self.assertion(
            "one_winner",
            &format!(
                "(SELECT COUNT(*) FROM _TQ_RUNS)={} AND
                (SELECT COUNT(*) FROM _TQ_RUNS WHERE PLAN_ID='{winner_id}')=1 AND
                (SELECT COUNT(*) FROM _TQ_RUNS WHERE PLAN_ID='{loser_id}')=0",
                before + 1
            ),
        )
    }

    fn temporal(&self) -> Result<()> {
        eprintln!("R9 START temporal_order");
        self.batch(
            "IN_USERS",
            2,
            &[(
                10,
                "SELECT 2,7,TO_TIMESTAMP_TZ('2026-01-01T10:00:00.000000003+00:00')",
            )],
        )?;
        self.apply(USERS, &[])?;
        self.batch(
            "IN_USERS",
            3,
            &[(
                11,
                "SELECT 3,7,TO_TIMESTAMP_TZ('2026-01-01T12:00:00.000000001+02:00'),'u7'
            UNION ALL SELECT 3,7,TO_TIMESTAMP_TZ('2026-01-01T10:00:00.000000002+00:00'),'late'",
            )],
        )?;
        self.apply(USERS, &[])?;
        self.apply("dwh.LIVE_USERS", &[])?;
        self.assertion(
            "nanoseconds",
            "(SELECT COUNT(*)=3 AND MAX(\"revision\")=TO_TIMESTAMP_TZ('2026-01-01T10:00:00.000000003+00:00')
            FROM USER_HISTORY WHERE \"id\"=7) AND NOT EXISTS(SELECT * FROM LIVE_USERS WHERE ID=7)
            AND EXISTS(SELECT * FROM DEALS WHERE BUYER_ID=7)",
        )?;
        Ok(())
    }

    // A changed USER_HISTORY can force base-only planning. Once DEALS
    // catches up, the managed path becomes available again. Check the
    // bound plan before explicitly consenting to either full comparison.
    fn rebind_totals(&self) -> Result<Value> {
        let preview = self.unchanged(self.refresh(TOTALS, &["--plan"])?, 0)?;
        let plan = &preview["plan"];
        if plan["action"] != "full_required" {
            return self.apply(TOTALS, &[]);
        }
        require(coverage_change(plan), "totals_coverage")?;
        let report = self.apply(TOTALS, &["--full"])?;
        require(report["plan"]["action"] == "full", "totals_full")?;
        eprintln!("R9 PASS totals_full_required");
        Ok(report)
    }

    fn migration(&self) -> Result<()> {
        eprintln!("R9 START migration");
        let model = fixtures::model(&self.schema).replace(
            "dwh.BUYER_TOTALS = totals",
            "totals.COPY = shop.PayingBuyers.total\ndwh.BUYER_TOTALS = totals",
        );
        fs::write(self.dir.join("model.lua"), model)?;
        self.sql("ALTER TABLE BUYER_TOTALS ADD COLUMN COPY DECFLOAT")?;
        self.sql(r#"ALTER TABLE BUYER_TOTALS_CHANGES ADD COLUMN "old_COPY" DECFLOAT,"new_COPY" DECFLOAT,"changed_COPY" BOOLEAN"#)?;
        let result = self.rebind_totals()?;
        require(
            result["plan"]["migration"]["backfill"]
                .as_array()
                .is_some_and(|fields| fields.iter().any(|f| f == "COPY")),
            "migration_copy",
        )?;
        self.compare(11)?;
        self.assertion(
            "backfill",
            "NOT EXISTS(SELECT * FROM BUYER_TOTALS WHERE COPY IS DISTINCT FROM TOTAL)",
        )
    }

    fn release(&mut self) -> Result<()> {
        eprintln!("R9 START release");
        let report = self.unchanged(self.refresh(RELEASE, &[])?, 0)?;
        let id = report["release_id"].as_str().ok_or("missing release ID")?;
        let expect = ["--expect", id];
        let second = self.unchanged(self.refresh(RELEASE, &expect)?, 0)?;
        require(second["release_id"] == id, "release_identity")?;
        self.rejected(
            self.refresh(RELEASE, &["--expect", id, "--dialect", "sqlite"])?,
            Rejection::Dialect,
        )?;
        let mut other = self.refresh(RELEASE, &expect)?;
        other.env("TYPEQL_REFRESH_SCOPE",json!({"connection":"different","role":env::var("SNOWFLAKE_ROLE")?,"policy":"synthetic"}).to_string());
        self.rejected(other, Rejection::Scope)?;
        self.publish("UPDATE BUYER_TOTALS SET TOTAL=TOTAL+1 WHERE BUYER_ID=7")?;
        self.rejected(self.refresh(RELEASE, &expect)?, Rejection::TamperedValue)?;
        self.publish("UPDATE BUYER_TOTALS SET TOTAL=TOTAL-1 WHERE BUYER_ID=7")?;
        self.unchanged(self.refresh(RELEASE, &expect)?, 0)?;
        // Advance the history alone so a required ancestor is now archived.
        self.batch("IN_DEALS", 12, &[(21, "VALUES (12,17,26,9,100,'paid')")])?;
        self.apply(HISTORY, &[])?;
        let new = self.unchanged(self.refresh(RELEASE, &[])?, 0)?;
        let new_id = new["release_id"]
            .as_str()
            .ok_or("missing revised release ID")?;
        self.sql(
            "CREATE TABLE SAVED_RUNS AS SELECT * FROM _TQ_RUNS WHERE TARGET='dwh.DEAL_HISTORY'
            AND VERSION=(SELECT MAX(VERSION)-1 FROM _TQ_RUNS WHERE TARGET='dwh.DEAL_HISTORY')",
        )?;
        self.assertion("archived_ancestor", "(SELECT COUNT(*) FROM SAVED_RUNS)>0")?;
        self.publish("DELETE FROM _TQ_RUNS WHERE PLAN_ID IN (SELECT PLAN_ID FROM SAVED_RUNS)")?;
        self.rejected(
            self.refresh(RELEASE, &["--expect", new_id])?,
            Rejection::MissingAncestor,
        )?;
        self.publish("INSERT INTO _TQ_RUNS SELECT * FROM SAVED_RUNS")?;
        self.unchanged(self.refresh(RELEASE, &["--expect", new_id])?, 0)?;
        self.mixed_cut()?;
        self.apply("dwh.DEAL_IDS", &[])?;
        self.apply("dwh.DEALS", &[])?;
        self.rebind_totals()?;
        self.compare(12)?;
        self.assertion(
            "buyer_switch",
            "(SELECT TOTAL FROM BUYER_TOTALS WHERE BUYER_ID=7)=40
            AND (SELECT TOTAL FROM BUYER_TOTALS WHERE BUYER_ID=9)=170
            AND NOT EXISTS(SELECT * FROM BUYER_TOTALS WHERE COPY IS DISTINCT FROM TOTAL)",
        )?;
        eprintln!("R9 PASS release");
        Ok(())
    }

    fn mixed_cut(&mut self) -> Result<()> {
        // The stored sums are at 11. The latest deals and the supplier
        // are at 12. A request for both the sum and a new aggregate must
        // use one coherent lineage, including after a base-only retry.
        let fresh = self.apply("dwh.DEALS", &[])?;
        let newer = &fresh["receipt"]["positions"];
        let latest = newer
            .as_array()
            .and_then(|positions| {
                positions
                    .iter()
                    .find(|p| p["address"]["table"] == "DEAL_HISTORY")
            })
            .ok_or("missing history input")?;
        let previous=self.scalar("SELECT RECEIPT FROM _TQ_RUNS WHERE TARGET='dwh.BUYER_TOTALS' ORDER BY REV DESC LIMIT 1")?;
        let old: Value = serde_json::from_str(&previous)?;
        let archived = old["positions"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(old["ancestors"].as_array().into_iter().flatten())
            .find(|p| p["address"]["table"] == "DEAL_HISTORY")
            .ok_or("missing lagging history")?;
        require(
            archived["generation"] == latest["generation"]
                && archived["version"].as_u64().and_then(|v| v.checked_add(1))
                    == latest["version"].as_u64(),
            "divergent_heads",
        )?;
        let model = self.dir.join("model.lua");
        let original = fs::read_to_string(&model)?;
        let audit = format!(
            r#"
local audit = shop.PayingBuyers:materialized_as {{
    database = "{}", table = "AUDIT", refresh = {{mode = "incremental"}},
}}
audit.BUYER_ID = shop.PayingBuyers.buyer_id
audit.TOTAL = shop.PayingBuyers.total
audit.LARGEST = Paid.amount:max{{by = key}}
dwh.AUDIT = audit
"#,
            self.schema
        );
        fs::write(&model, format!("{original}\n{audit}"))?;
        self.provision("AUDIT")?;
        let plan = self.unchanged(self.refresh("dwh.AUDIT", &["--plan"])?, 0)?;
        let planned = coherent_history(
            plan["plan"]["request"]["discovery"]["intervals"]
                .as_array()
                .ok_or("missing cut")?,
        )
        .ok_or("inconsistent audit plan")?;
        require(
            plan["plan"]["action"] == "initial" && (planned == latest || planned == archived),
            "mixed_cut",
        )?;
        let actual = self.apply("dwh.AUDIT", &[])?;
        let applied = coherent_history(
            actual["plan"]["request"]["discovery"]["intervals"]
                .as_array()
                .ok_or("missing publication cut")?,
        )
        .ok_or("inconsistent audit publication")?;
        require(applied == planned, "changed_audit_cut")?;
        let cut = if applied == latest { 12 } else { 11 };
        let reference="SELECT BUYER_ID,SUM(AMOUNT) TOTAL,MAX(AMOUNT) LARGEST FROM live WHERE STATUS='paid' GROUP BY BUYER_ID";
        require(
            self.scalar(&comparison(
                cut,
                "AUDIT",
                "BUYER_ID,TOTAL,LARGEST",
                reference,
            ))? == "1",
            "audit_values",
        )?;
        fs::write(&model, original)?;
        eprintln!("R9 PASS mixed_cut");
        Ok(())
    }

    fn reset(&self, first: &Value) -> Result<()> {
        eprintln!("R9 START reset");
        let model = fs::read_to_string(self.dir.join("model.lua"))?.replace("IN_DEALS", "REPLAY");
        fs::write(self.dir.join("model.lua"), model)?;
        // The replacement supplier starts from an independent complete
        // snapshot, including previously deleted keys. Never roll back
        // the maximum revision or erase older accepted states.
        let snapshot = |fields: &str, condition: &str| {
            format!(
                r#"{} SELECT 1,"id","revision"{fields} FROM states JOIN latest USING("id","revision") WHERE {condition}"#,
                REFERENCE.replace("@cut", "12")
            )
        };
        self.batch(
            "REPLAY",
            1,
            &[
                (10, &snapshot("", "VERSION IS NULL")),
                (11, &snapshot(",BUYER_ID,AMOUNT,STATUS", "VERSION=1")),
                (
                    12,
                    &snapshot(",BUYER_ID,AMOUNT,STATUS,DISCOUNT", "VERSION=2"),
                ),
            ],
        )?;
        let reset = self.apply(HISTORY, &["--reset"])?;
        require(
            reset["receipt"]["publication"]["generation"]
                != first["receipt"]["publication"]["generation"],
            "generation",
        )?;
        self.recover(HISTORY, first)?;
        self.compare(12)?;
        eprintln!("R9 PASS reset");
        Ok(())
    }
}

const COVERAGE: &str = "missing history or changed input coverage requires a full comparison";

fn coverage_change(plan: &Value) -> bool {
    let discovery = &plan["request"]["discovery"];
    let prior = &discovery["previous"]["positions"];
    let selected = &discovery["intervals"];
    let was = |table: &str| {
        prior
            .as_array()
            .is_some_and(|ps| ps.iter().any(|p| p["address"]["table"] == table))
    };
    let now = |table: &str| {
        selected
            .as_array()
            .is_some_and(|xs| xs.iter().any(|x| x["to"]["address"]["table"] == table))
    };
    plan["diagnostics"]
        .as_array()
        .is_some_and(|ds| ds.iter().any(|d| d == COVERAGE))
        && (was("DEALS") && now("DEAL_HISTORY") || was("DEAL_HISTORY") && now("DEALS"))
        && was("DEALS") != now("DEALS")
}

fn coherent_history(intervals: &[Value]) -> Option<&Value> {
    let mut history = None;
    for input in intervals {
        let ancestors = input["ancestors"].as_array()?;
        for position in ancestors.iter().chain([&input["to"]]) {
            if position["address"]["table"] == "DEAL_HISTORY"
                && history
                    .replace(position)
                    .is_some_and(|known| known != position)
            {
                return None;
            }
        }
    }
    history
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn totals_rebind_only_on_a_confirmed_change_of_coverage() {
        let plan = |before: &str, after: &str, diagnostic: &str| {
            json!({
                "request": {"discovery": {
                    "previous": {"positions": [{"address":{"table":before}}]},
                    "intervals": [{"to":{"address":{"table":after}}}]
                }},
                "diagnostics": [diagnostic]
            })
        };
        assert!(coverage_change(&plan("DEALS", "DEAL_HISTORY", COVERAGE)));
        assert!(coverage_change(&plan("DEAL_HISTORY", "DEALS", COVERAGE)));
        assert!(!coverage_change(&plan("DEALS", "DEALS", COVERAGE)));
        assert!(!coverage_change(&plan(
            "DEALS",
            "DEAL_HISTORY",
            "unrelated"
        )));
        assert!(!coverage_change(&plan("DEALS", "OTHER", COVERAGE)));
    }

    #[test]
    fn diamond_must_share_an_exact_ancestor() {
        let branch = |version| json!({"ancestors":[{"address":{"table":"DEAL_HISTORY"},"version":version,"generation":"g"}]});
        assert!(coherent_history(&[branch(11), branch(11)]).is_some());
        assert!(coherent_history(&[branch(11), branch(12)]).is_none());
        assert!(coherent_history(&[]).is_none());
    }
    #[test]
    fn references_exclude_outputs_and_compare_multiplicities() {
        for name in ["BUYER_TOTALS", "DEALS", "DEAL_HISTORY", "DEAL_IDS"] {
            assert!(!REFERENCE.contains(&format!("FROM {name}")));
        }
        let query = comparison(8, "DEALS", "ID", r#"SELECT DISTINCT "id" ID FROM states"#);
        assert_eq!(query.matches(" MINUS ").count(), 2);
        assert!(query.contains("b <= 8"));
        assert_eq!(query.matches("COUNT(*) n").count(), 2);
        assert!(query.contains(r#"MAX("revision")"#));
    }
}
