//! The registry is the publication boundary even when the raw table
//! already contains complete later deliveries and malformed drafts.
use super::{example, revisioned, rows, Case, Deal, Integer};
use revisioned::{producer::manifest, Event::Live};

#[derive(Clone, Copy)]
enum Input {
    Operations,
    States,
}

impl Input {
    fn key(self) -> &'static str {
        match self {
            Self::Operations => "ID",
            Self::States => "id",
        }
    }

    fn target(self) -> &'static str {
        match self {
            Self::Operations => "DEALS",
            Self::States => "DEAL_HISTORY",
        }
    }

    fn start(self) -> Case {
        let c = match self {
            Self::Operations => {
                let c = Case::new(&example::model());
                c.users(7..=7);
                c.stage(1, &[Deal(17, 7, Some(10), "paid")]);
                c.publish("DEALS", 1, "snapshot", false);
                c
            }
            Self::States => {
                let c = revisioned::setup();
                revisioned::publish(
                    &c,
                    "DEALS",
                    1,
                    "snapshot",
                    false,
                    &[Live(17, 1, 1, 7, Some(10), "paid")],
                );
                c
            }
        };
        self.check(&c, 1);
        c
    }

    fn stage_later(self, c: &Case) {
        match self {
            Self::Operations => c.stage(3, &[Deal(19, 7, Some(30), "paid")]),
            Self::States => c
                .raw
                .execute_batch("INSERT INTO DEALS_V1 VALUES(3,19,1,7,30,'paid')")
                .unwrap(),
        }
    }

    fn publish(self, c: &Case, id: i64) {
        match self {
            Self::Operations => c.publish("DEALS", id as u64, "delta", false),
            Self::States => manifest(&c.raw, "DEALS", id, "delta", false, &[0, 1]),
        }
    }

    fn check(self, c: &Case, id: u64) {
        let run = c.run(self.target(), &[]);
        assert_eq!(run.position("DEALS"), id);
        assert_eq!(run.receipt.counters.rows_after, id);
        assert_eq!(
            rows(
                &c.raw,
                "SELECT DISTINCT batch_id FROM BATCHES WHERE source='raw.DEALS' ORDER BY 1"
            ),
            (1..=id)
                .map(|n| vec![Integer(n as i64)])
                .collect::<Vec<_>>()
        );
        assert_eq!(
            rows(
                &c.dwh,
                &format!(
                    "SELECT {key},CAST(AMOUNT AS INTEGER) FROM {} ORDER BY {key}",
                    self.target(),
                    key = self.key()
                )
            ),
            (1..=id as i64)
                .map(|n| vec![Integer(16 + n), Integer(10 * n)])
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn edits_before_publication_are_invisible_in_both_protocols() {
    for input in [Input::Operations, Input::States] {
        let c = input.start();
        input.stage_later(&c);
        let (draft, repair, table) = match input {
            Input::Operations => (
                "INSERT INTO DEALS(_batch_id,_seq,_op,ID,BUYER_ID,AMOUNT,STATUS)
                 VALUES(2,1,'draft',18,-1,x'ff','unfinished')",
                "UPDATE DEALS SET _op='update',BUYER_ID=7,AMOUNT=20,STATUS='paid' WHERE _batch_id=2",
                "DEALS"
            ),
            Input::States => (
                "INSERT INTO DEALS_V1 VALUES(2,18,'draft',-1,x'ff','unfinished')",
                "UPDATE DEALS_V1 SET revision=1,BUYER_ID=7,AMOUNT=20,STATUS='paid' WHERE _batch_id=2",
                "DEALS_V1"
            ),
        };
        for edit in [draft, repair] {
            c.raw.execute_batch(edit).unwrap();
            input.check(&c, 1);
        }
        input.publish(&c, 2);
        input.check(&c, 2);
        input.publish(&c, 3);
        input.check(&c, 3);

        // Fault injection on a disposable source. Keeping COUNT(*) intact
        // does not allow the supplier to amend a committed delivery.
        let before = rows(&c.dwh, "SELECT * FROM _tq_heads ORDER BY target");
        assert_eq!(
            c.raw
                .execute(
                    &format!("UPDATE {table} SET AMOUNT=21 WHERE _batch_id=2"),
                    []
                )
                .unwrap(),
            1
        );
        let error = c.reject(input.target(), None);
        assert!(
            error.contains("fingerprint") || error.contains("content_hash"),
            "{error}"
        );
        assert_eq!(
            before,
            rows(&c.dwh, "SELECT * FROM _tq_heads ORDER BY target")
        );
    }
}

#[test]
fn published_gap_blocks_advancement_in_both_protocols() {
    for input in [Input::Operations, Input::States] {
        let c = input.start();
        input.stage_later(&c);
        let before = rows(&c.dwh, "SELECT * FROM _tq_heads ORDER BY target");
        input.publish(&c, 3);
        let error = c.reject(input.target(), None);
        assert!(error.contains("gap"), "{error}");
        assert_eq!(
            before,
            rows(&c.dwh, "SELECT * FROM _tq_heads ORDER BY target")
        );
        assert_eq!(
            rows(
                &c.dwh,
                &format!("SELECT {} FROM {}", input.key(), input.target())
            ),
            vec![vec![Integer(17)]]
        );
    }
}

#[test]
fn replacing_rows_and_their_hash_cannot_rewrite_an_accepted_manifest() {
    let input = Input::States;
    let c = input.start();
    let before = rows(&c.dwh, "SELECT * FROM _tq_heads ORDER BY target");
    // A forged prefix cannot replace the original, even if the new
    // digest matches the new raw data and the row count is identical.
    c.raw
        .execute_batch(
            "INSERT INTO DEALS_V1 VALUES(2,18,1,7,20,'paid');
         CREATE TABLE original_manifest AS SELECT * FROM BATCHES
            WHERE source='raw.DEALS' AND batch_id=1;
         CREATE TABLE original_rows AS SELECT * FROM DEALS_V1 WHERE _batch_id=1;",
        )
        .unwrap();
    c.raw
        .execute_batch(
            "UPDATE DEALS_V1 SET AMOUNT=11 WHERE _batch_id=1;
         DELETE FROM BATCHES WHERE source='raw.DEALS' AND batch_id=1;",
        )
        .unwrap();
    manifest(&c.raw, "DEALS", 1, "snapshot", false, &[0, 1, 2]);
    let error = c.reject(input.target(), None);
    assert!(
        error.contains("accepted manifest or format changed at batch 1"),
        "{error}"
    );
    assert_eq!(
        before,
        rows(&c.dwh, "SELECT * FROM _tq_heads ORDER BY target")
    );
    c.raw
        .execute_batch(
            "BEGIN;
         DELETE FROM DEALS_V1 WHERE _batch_id=1;
         INSERT INTO DEALS_V1 SELECT * FROM original_rows;
         DELETE FROM BATCHES WHERE source='raw.DEALS' AND batch_id=1;
         INSERT INTO BATCHES SELECT * FROM original_manifest;
         COMMIT;",
        )
        .unwrap();
    let verified = c.run(input.target(), &[]);
    assert_eq!(verified.plan.action, super::Action::Verify);
    assert_eq!(verified.position("DEALS"), 1);
    input.publish(&c, 2);
    input.check(&c, 2);
}
