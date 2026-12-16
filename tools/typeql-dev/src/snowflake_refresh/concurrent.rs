//! The only other writer in this UUID schema is the packaged adapter.
//! Wait for its actual compare-and-swap, not a local scheduling delay.
use super::*;

// SQL API sessions are not persistent. Keep the lock, observation and input
// write in one request. A missing or ambiguous observation aborts the write.
const WRITER: &str = r#"
EXECUTE IMMEDIATE $$
DECLARE
    holder NUMBER;
    observed VARCHAR;
    waiter VARCHAR;
    deadline TIMESTAMP_LTZ;
BEGIN
    BEGIN TRANSACTION;
    UPDATE _TQ_LOCK SET REV=REV+1;
    IF (COALESCE(SQLROWCOUNT, 0) <> 1) THEN
        ROLLBACK; RETURN NULL;
    END IF;
    holder := CURRENT_TRANSACTION();
    deadline := DATEADD(second, 90, CURRENT_TIMESTAMP());
    FOR i IN 1 TO 90 DO
        SHOW LOCKS;
        observed := SQLID;
        SELECT IFF(COUNT(*)=2 AND
                   COUNT_IF("status"='HOLDING' AND "transaction"=:holder)=1 AND
                   COUNT_IF("status"='WAITING' AND "transaction"<>:holder)=1,
                   MAX(IFF("status"='WAITING', "query_id", NULL)), NULL)
          INTO :waiter
          FROM TABLE(RESULT_SCAN(:observed))
          WHERE "resource"=CURRENT_DATABASE() || '.' || CURRENT_SCHEMA() || '._TQ_LOCK';
        IF (CURRENT_TIMESTAMP() >= deadline) THEN
            BREAK;
        END IF;
        IF (waiter IS NOT NULL AND waiter <> '' AND CURRENT_TRANSACTION() = holder) THEN
            UPDATE USER_HISTORY SET NAME='during_execute'
             WHERE "id"=7 AND VERSION=1 AND NAME='u7';
            IF (COALESCE(SQLROWCOUNT, 0) = 1) THEN
                COMMIT; RETURN waiter;
            END IF;
            BREAK;
        END IF;
        CALL SYSTEM$WAIT(1);
    END FOR;
    ROLLBACK; RETURN NULL;
EXCEPTION WHEN OTHER THEN
    ROLLBACK; RAISE;
END; $$"#;

fn query_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

impl Suite {
    pub(super) fn concurrent_input(&self, target: &str) -> Result<()> {
        eprintln!("R9 START concurrent_input");
        let before = self.state(0)?;
        let marker = self.dir.join("executing");
        require(!marker.exists(), "stale_execute_marker")?;
        let mut cli = self.refresh(target, &[])?;
        cli.env("TYPEQL_R9_MODE", "during_execute");
        let (witness, result) = thread::scope(|scope| {
            let child = scope.spawn(|| cli.output());
            // The proxy signals only after validating the Execute addresses.
            for _ in 0..1200 {
                if marker.exists() || child.is_finished() {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
            let witness = if marker.exists() && !child.is_finished() {
                self.scalar(WRITER)
            } else {
                Err("missing Execute".into())
            };
            (witness, child.join())
        });

        // Also restore after lost SQL API replies or a failed CLI process.
        let row = r#"SELECT NAME FROM USER_HISTORY WHERE "id"=7 AND VERSION=1"#;
        let changed = self.scalar(row)? == "during_execute";
        if changed {
            change_check(&self.backend, "during_execute", "u7")?;
        }
        require(self.scalar(row)? == "u7", "restore_check_input")?;
        require(
            witness.as_ref().is_ok_and(|id| query_id(id)),
            "missing_waiting_query",
        )?;
        let id = witness?;
        require(changed && self.state(2)? == before, "concurrent_state")?;
        eprintln!("R9 WAITING query_id={id}");
        let output = result.map_err(|_| "CLI thread failed")??;
        let diagnostics = String::from_utf8_lossy(&output.stderr);
        require(
            output.status.code() == Some(1)
                && attempted(&diagnostics).is_some()
                && diagnostics.contains("stale: Snowflake writer advanced revision"),
            "concurrent_rejection",
        )?;
        eprintln!("R9 PASS concurrent_input");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_query_ids_reach_the_wait_log() {
        let id = "01b5b715-0002-852b-0000-a99500665352";
        assert!(query_id(id));
        assert!(!query_id(&id.replace('-', "0")));
        assert!(!query_id("WAITING"));
        assert!(!query_id(&format!("{id}\n")));
    }
}
