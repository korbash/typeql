//! Opt-in R9 producer checks on the synthetic user history after temporal().
use super::*;
use std::sync::Barrier;

const USERS: &str = "dwh.USER_HISTORY";
const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

// Each statement runs in a fresh SQL API session. Freeze the expected
// manifest (including its original timestamp) outside BATCHES before
// issuing either write. No retry may silently regenerate this expectation.
fn publication(schema: &str, batch: u64, hashes: &[(u64, String)]) -> String {
    let source = format!("SOURCE='{schema}.IN_USERS'");
    let selected = format!("{source} AND BATCH_ID={batch}");
    let checks = hashes
        .iter()
        .map(|(version, hash)| {
            format!(
                "SELECT COUNT(*) INTO :matched FROM R9_READY r, ({hash}) d
         WHERE r.BATCH_ID={batch} AND r.VERSION={version}
           AND r.\"ROWS\"=1 AND d.N=1 AND r.CONTENT_HASH=d.DIGEST;
         IF (matched <> 1) THEN ROLLBACK; RETURN 'changed'; END IF;"
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let parts = hashes.len();
    format!(
        "EXECUTE IMMEDIATE $$
         DECLARE matched NUMBER; existing NUMBER;
         BEGIN
           BEGIN TRANSACTION;
           UPDATE _TQ_LOCK SET REV=REV+1;
           IF (COALESCE(SQLROWCOUNT, 0) <> 1) THEN ROLLBACK; RETURN 'lock'; END IF;
           {checks}
           SELECT COUNT(*) INTO :existing FROM BATCHES WHERE {selected};
           IF (existing <> 0) THEN
             SELECT COUNT(*) INTO :matched FROM (
               SELECT * FROM R9_READY WHERE {selected}
               MINUS SELECT * FROM BATCHES WHERE {selected});
             ROLLBACK;
             IF (existing = {parts} AND matched = 0) THEN RETURN 'replay'; END IF;
             RETURN 'conflict';
           END IF;
           SELECT COUNT(DISTINCT BATCH_ID) INTO :matched FROM BATCHES
             WHERE {source} AND BATCH_ID BETWEEN 1 AND {batch}-1;
           IF (matched <> {batch}-1) THEN ROLLBACK; RETURN 'gap'; END IF;
           INSERT INTO BATCHES SELECT * FROM R9_READY WHERE {selected};
           IF (COALESCE(SQLROWCOUNT, 0) <> {parts}) THEN ROLLBACK; RETURN 'parts'; END IF;
           COMMIT;
           RETURN 'published';
         EXCEPTION WHEN OTHER THEN ROLLBACK; RAISE; END; $$"
    )
}

impl Suite {
    pub(super) fn producer(&self) -> Result<()> {
        eprintln!("R9 START producer");
        self.hash_vectors()?;

        // temporal() has already accepted 1..3. Publish empty deltas
        // through 10 and remember both the selected cut and physical data.
        for n in 4..=10 {
            self.batch("IN_USERS", n, &[(10, "")])?;
        }
        let prefix = self.user_cut(10)?;
        let before = self.user_state()?;

        // While 1..10 are visible, 12 has conflicting copies and 11
        // disagrees with a previously accepted (id, revision). Neither may
        // influence a check, the history, or any of its fingerprints.
        self.publish(
            "INSERT INTO IN_USERS_11
            SELECT 12,80,TO_TIMESTAMP_TZ('2026-02-01T00:00:03+00:00'),column1
            FROM VALUES ('wrong'),('extra')",
        )?;
        self.publish(
            "INSERT INTO IN_USERS_11
            SELECT 11,7,TO_TIMESTAMP_TZ('2026-01-01T10:00:00.000000001+00:00'),'conflict'",
        )?;
        self.drafts_hidden(&prefix, &before)?;
        self.publish(
            r#"DELETE FROM IN_USERS_11 WHERE "_batch_id"=12 AND NAME='extra';
            UPDATE IN_USERS_11 SET NAME='restored' WHERE "_batch_id"=12"#,
        )?;
        self.publish(
            r#"UPDATE IN_USERS_11 SET "id"=80, NAME='first',
            "revision"=TO_TIMESTAMP_TZ('2026-02-01T00:00:01+00:00') WHERE "_batch_id"=11;
            INSERT INTO IN_USERS_10 SELECT 11,80,TO_TIMESTAMP_TZ('2026-02-01T00:00:02+00:00')"#,
        )?;
        self.drafts_hidden(&prefix, &before)?;

        // This is private producer state. A prepared manifest grants no
        // visibility. Publish the entire multi-part 11 before 12.
        self.sql("CREATE TABLE R9_READY LIKE BATCHES")?;
        let eleven = self.prepare_delivery(11, &[0, 1])?;
        let twelve = self.prepare_delivery(12, &[1])?;
        require(self.scalar(&twelve)? == "gap", "producer_predecessor")?;
        self.bad_manifests()?;
        self.drafts_hidden(&prefix, &before)?;

        // Two separate SQL API requests race for the same publication.
        self.repeat_delivery(&eleven, ["published", "replay"])?;
        self.user_cut(11)?;
        self.assertion(
            "producer_11",
            r#"
          (SELECT COUNT(*)=2 AND MIN(BATCH_ID)=11 AND MAX(BATCH_ID)=11
              AND COUNT_IF(VERSION=1 AND NAME='first')=1
              AND COUNT_IF(VERSION IS NULL AND NAME IS NULL)=1
             FROM USER_HISTORY WHERE "id"=80)
          AND (SELECT COUNT(*)=2 FROM BATCHES WHERE SOURCE LIKE '%.IN_USERS' AND BATCH_ID>=11)
          AND NOT EXISTS(SELECT * FROM "USER_HISTORY__typeql_batches" WHERE BATCH_ID>11)"#,
        )?;

        // Discard the result after the server call. Both restarted
        // producers must infer the outcome from the original manifest.
        drop(self.sql(&twelve)?);
        self.repeat_delivery(&twelve, ["replay", "replay"])?;
        let accepted = self.user_cut(12)?;
        self.assertion(
            "producer_12",
            r#"
          (SELECT COUNT(*)=3 AND COUNT_IF(BATCH_ID=12 AND NAME='restored')=1
             FROM USER_HISTORY WHERE "id"=80)
          AND (SELECT COUNT(*)=3 FROM BATCHES WHERE SOURCE LIKE '%.IN_USERS' AND BATCH_ID>=11)
          AND (SELECT COUNT(*)=2 FROM IN_USERS_11 WHERE "_batch_id" IN (11,12))
          AND (SELECT COUNT(*)=1 FROM IN_USERS_10 WHERE "_batch_id"=11)
          AND (SELECT COUNT(*)=12 AND COUNT(DISTINCT BATCH_ID)=12
                 FROM "USER_HISTORY__typeql_batches")"#,
        )?;

        let original = self.user_state()?;
        self.sql(
            r#"CREATE TABLE R9_ORIGINAL_ROWS AS SELECT * FROM IN_USERS_11 WHERE "_batch_id"=11"#,
        )?;
        self.sql(&format!(
            "CREATE TABLE R9_ORIGINAL_MANIFEST AS SELECT * FROM BATCHES
             WHERE SOURCE='{}.IN_USERS' AND BATCH_ID=11",
            self.schema
        ))?;

        // Deliberate corruption in this disposable schema only. Replaying
        // the accepted prefix must detect the same-count raw substitution.
        self.publish(r#"UPDATE IN_USERS_11 SET NAME='swapped' WHERE "_batch_id"=11"#)?;
        require(self.scalar(&eleven)? == "changed", "producer_substitution")?;
        self.rejected(self.refresh(USERS, &[])?, Rejection::Registry)?;
        // A matching replacement hash must still disagree with the
        // original accepted manifest in the consumer's archive.
        let source = format!("{}.IN_USERS", self.schema);
        let layout = self.scalar(&format!(
            "SELECT LAYOUT FROM SCHEMAS WHERE SOURCE='{source}' AND SCHEMA_VERSION=11"
        ))?;
        let hash = (self.backend.hash_sql)("IN_USERS_11", 11, &layout)?;
        self.publish(&format!(
            "UPDATE BATCHES SET CONTENT_HASH=(SELECT DIGEST FROM ({hash}))
                WHERE SOURCE='{source}' AND BATCH_ID=11 AND VERSION=1"
        ))?;
        self.rejected(self.refresh(USERS, &[])?, Rejection::ChangedManifest)?;

        // Restore the exact raw rows and all parts of the manifest in one
        // transaction. Discovery must freshly verify the restored prefix.
        self.publish(&format!(
            r#"DELETE FROM IN_USERS_11 WHERE "_batch_id"=11;
            INSERT INTO IN_USERS_11 SELECT * FROM R9_ORIGINAL_ROWS;
            DELETE FROM BATCHES WHERE SOURCE='{source}' AND BATCH_ID=11;
            INSERT INTO BATCHES SELECT * FROM R9_ORIGINAL_MANIFEST"#,
        ))?;
        let verified = self.user_cut(12)?;
        require(
            verified["plan"]["action"] == "verify"
                && verified["receipt"]["publication"] == accepted["receipt"]["publication"]
                && verified["receipt"]["positions"] == accepted["receipt"]["positions"]
                && self.user_state()? == original,
            "producer_restoration",
        )?;
        eprintln!("R9 PASS producer");
        Ok(())
    }

    fn user_cut(&self, n: u64) -> Result<Value> {
        let report = self.apply(USERS, &[])?;
        let d = &report["plan"]["request"]["discovery"];
        let receipt = &report["receipt"];
        require(
            receipt["positions"][0]["address"]["table"] == "IN_USERS"
                && receipt["positions"][0]["version"] == n
                && d["available_through"].is_null(),
            "producer_cut",
        )?;
        Ok(report)
    }

    fn user_state(&self) -> Result<Rows> {
        self.sql(
            r#"SELECT 1, COUNT(*), HASH_AGG(*) FROM USER_HISTORY
             UNION ALL SELECT 2, COUNT(*), HASH_AGG(*) FROM USER_HISTORY_CHANGES
             UNION ALL SELECT 3, COUNT(*), HASH_AGG(*) FROM "USER_HISTORY__typeql_batches"
             UNION ALL SELECT 4, COUNT(*), HASH_AGG(*) FROM BATCHES ORDER BY 1"#,
        )
    }

    fn drafts_hidden(&self, prefix: &Value, before: &Rows) -> Result<()> {
        let verified = self.user_cut(10)?;
        let receipt = &verified["receipt"];
        require(
            verified["plan"]["action"] == "verify"
                && receipt["publication"] == prefix["receipt"]["publication"]
                && receipt["positions"] == prefix["receipt"]["positions"]
                && &self.user_state()? == before,
            "producer_draft",
        )
    }

    fn prepare_delivery(&self, batch: u64, versions: &[u64]) -> Result<String> {
        let source = format!("{}.IN_USERS", self.schema);
        let mut hashes = Vec::new();
        let mut parts = Vec::new();
        for &version in versions {
            let id = version + 10;
            let layout = self.scalar(&format!(
                "SELECT LAYOUT FROM SCHEMAS WHERE SOURCE='{source}' AND SCHEMA_VERSION={id}"
            ))?;
            let hash = (self.backend.hash_sql)(&format!("IN_USERS_{id}"), batch, &layout)?;
            parts.push(format!(
                "SELECT '{source}',{batch},{version},{id},'delta',FALSE,
                 stamp,'{}',p.* FROM ({hash}) p CROSS JOIN ts",
                json!(versions)
            ));
            hashes.push((version, hash));
        }
        self.publish(&format!(
            "INSERT INTO R9_READY WITH ts AS (SELECT CURRENT_TIMESTAMP()::TIMESTAMP_TZ(9) stamp) {}",
            parts.join(" UNION ALL ")
        ))?;
        Ok(publication(&self.schema, batch, &hashes))
    }

    fn repeat_delivery(&self, sql: &str, expected: [&str; 2]) -> Result<()> {
        let start = Barrier::new(2);
        let run = || {
            start.wait();
            self.scalar(sql).ok()
        };
        let (a, b) = thread::scope(|s| {
            let other = s.spawn(run);
            (run(), other.join())
        });
        let mut replies = [a, b.map_err(|_| "producer thread failed")?];
        replies.sort();
        require(
            replies.each_ref().map(Option::as_deref) == expected.map(Some),
            "producer_race",
        )
    }

    fn bad_manifests(&self) -> Result<()> {
        for (copy, predicate) in [
            ("R9_GAP", "BATCH_ID=12"),
            ("R9_PARTIAL", "BATCH_ID=11 AND VERSION=1"),
        ] {
            self.sql(&format!(
                "CREATE TABLE {copy} AS SELECT * FROM BATCHES
                 UNION ALL SELECT * FROM R9_READY WHERE {predicate}"
            ))?;
            let mut command = self.refresh(USERS, &[])?;
            command.env("TYPEQL_REFRESH_BATCHES", format!("{}.{copy}", self.schema));
            self.rejected(command, Rejection::Registry)?;
        }
        Ok(())
    }

    // These are the _batch_id, id, revision, NOTE vectors from the producer
    // guide. Verify SQL results against constants, never two SQL hashes
    // generated by the same code. D contains an actual NUL.
    fn hash_vectors(&self) -> Result<()> {
        let layout = r#"{
            "_batch_id":{"type":"NUMBER(38,0)","nullable":false},
            "id":{"type":"NUMBER(38,0)","nullable":false},
            "revision":{"type":"NUMBER(38,0)","nullable":false},
            "NOTE":{"type":"VARCHAR","nullable":true}
        }"#;
        self.sql(
            r#"CREATE TABLE R9_VECTORS ("_batch_id" NUMBER NOT NULL,
            "id" NUMBER NOT NULL, "revision" NUMBER NOT NULL, NOTE VARCHAR)"#,
        )?;
        let hash = (self.backend.hash_sql)("R9_VECTORS", 7, layout)?;
        let a = "SELECT 7,17,10,'ёж'";
        let b = "SELECT 7,18,20,NULL";
        let ab = "43403101eaea4d7cbbbf0f2b4a4cd0be57f9d481136e1aaf23784eb4685b2236";
        for (values, n, expected) in [
            (format!("{a} WHERE FALSE"), 0, EMPTY),
            (
                a.into(),
                1,
                "a2e9a0cbc03ce1ecc3d8153987f43a65a906184b58614029d94697eff1c6b413",
            ),
            (
                b.into(),
                1,
                "e065a69dde2992444ec60045fa183a09199f7cc9805f28eb003d7d4f52395c10",
            ),
            (
                "SELECT 7,18,20,''".into(),
                1,
                "6ce1451435526a2129a57fb8b288f3b7f25eb495f723b8eed00f8c846fd5726b",
            ),
            (
                "SELECT 7,-1,9007199254740993,'a'||CHR(0)||'b'".into(),
                1,
                "6540128d9bc0ad575e92357f96e993033f8f0a3038de627a4d99bff89e16e1b0",
            ),
            (format!("{a} UNION ALL {b}"), 2, ab),
            (format!("{b} UNION ALL {a}"), 2, ab),
            (
                format!("{a} UNION ALL {a} UNION ALL {b}"),
                3,
                "749ea98b039ac793b071f12bfffd22201b89124109b8ba1003d7db925d6bfa99",
            ),
            (
                format!("{a} FROM TABLE(GENERATOR(ROWCOUNT => 4097))"),
                4097,
                "bfeee46e2210fb8e457f83e7d7dddb1b2f35e6fdd43da277c1b7b996b6a48c4e",
            ),
        ] {
            self.publish(&format!(
                "DELETE FROM R9_VECTORS; INSERT INTO R9_VECTORS {values}"
            ))?;
            require(
                self.sql(&hash)? == vec![vec![Some(n.to_string()), Some(expected.into())]],
                "portable_hash",
            )?;
        }
        self.deleted_hash_vectors()?;
        eprintln!("R9 PASS producer_hash");
        Ok(())
    }

    fn deleted_hash_vectors(&self) -> Result<()> {
        let layout = r#"{
            "_batch_id":{"type":"NUMBER(38,0)","nullable":false},
            "id":{"type":"NUMBER(38,0)","nullable":false},
            "revision":{"type":"NUMBER(38,0)","nullable":false}
        }"#;
        self.sql(
            r#"CREATE TABLE R9_DELETED ("_batch_id" NUMBER NOT NULL,
            "id" NUMBER NOT NULL, "revision" NUMBER NOT NULL)"#,
        )?;
        let hash = (self.backend.hash_sql)("R9_DELETED", 2, layout)?;
        let r = "SELECT 2,17,20";
        let s = "SELECT 2,19,21";
        let rs = "108b2957fccfb258a4e1bff750f2b92f0f2b3cff4e88627a62ac0050f86501c1";
        for (values, n, expected) in [
            (
                r.into(),
                1,
                "e4a101c9bfeb7461c92516b368dc0ad15f5eccad3787d5999b6f2d6b06c7d87c",
            ),
            (
                "SELECT 2,17,21".into(),
                1,
                "2aa6ad0f0cd1e375c9086ddf8008596229915bb19ca957ef0d41d6582f1bf5b0",
            ),
            (format!("{r} UNION ALL {s}"), 2, rs),
            (format!("{s} UNION ALL {r}"), 2, rs),
            (
                format!("{r} UNION ALL {r} UNION ALL {s}"),
                3,
                "7f3f1d372c6ca89fc58e68fd82b1b116304d13f079de84d8954d650f18c7708d",
            ),
            (
                format!("{r} FROM TABLE(GENERATOR(ROWCOUNT => 4096))"),
                4096,
                "29339ab642260b2ae896fed232817552f0e69c8007de3b6ae28f09b5f1ebc9e2",
            ),
            (
                format!("{r} FROM TABLE(GENERATOR(ROWCOUNT => 4097))"),
                4097,
                "cea4828424178b615e755543513c3e63671a9fdbc634738b45cdcfc1ca378e60",
            ),
        ] {
            self.publish(&format!(
                "DELETE FROM R9_DELETED; INSERT INTO R9_DELETED {values}"
            ))?;
            require(
                self.sql(&hash)? == vec![vec![Some(n.to_string()), Some(expected.into())]],
                "deleted_hash",
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publisher_serializes_before_reading_and_retries_without_rewriting() {
        let sql = publication("R9", 11, &[(0, "part_zero".into()), (1, "part_one".into())]);
        let lock = sql.find("UPDATE _TQ_LOCK").unwrap();
        let reread = sql.find("FROM BATCHES").unwrap();
        let replay = sql.find("RETURN 'replay'").unwrap();
        let insert = sql.find("INSERT INTO BATCHES").unwrap();
        for part in ["part_zero", "part_one"] {
            let hash = sql.find(part).unwrap();
            assert!(lock < hash && hash < reread);
        }
        assert!(reread < replay && replay < insert);
        assert!(sql.contains("existing = 2 AND matched = 0"));
        assert!(sql.contains("SOURCE='R9.IN_USERS' AND BATCH_ID=11"));
        assert!(sql.contains("MINUS SELECT * FROM BATCHES"));
        assert_eq!(sql.matches("INSERT INTO BATCHES").count(), 1);
        assert!(!sql.contains("UPDATE BATCHES"));
        assert!(!sql.contains("DELETE FROM BATCHES"));
    }
}
