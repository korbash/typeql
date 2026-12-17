//! The registry is the publication boundary even when the raw table
//! already contains complete later deliveries and malformed drafts.
use super::{revisioned, rows, Case, Integer};
use revisioned::{producer::manifest, Event::Live};

fn start() -> Case {
    let c = revisioned::setup();
    revisioned::publish(
        &c,
        "DEALS",
        1,
        false,
        &[Live(17, 1, 1, 7, Some(10), "paid")],
    );
    check(&c, 1);
    c
}
fn stage_later(c: &Case) {
    c.raw
        .execute_batch("INSERT INTO DEALS_V1 VALUES(3,19,1,7,30,'paid')")
        .unwrap();
}
fn publish(c: &Case, id: i64) {
    manifest(&c.raw, "DEALS", id, false, &[0, 1])
}
fn check(c: &Case, id: u64) {
    let run = c.run("DEAL_HISTORY", &[]);
    assert_eq!(run.position("DEALS"), id);
    assert_eq!(run.receipt.counters.rows_after, id);
    assert_eq!(
        rows(
            &c.raw,
            "SELECT batch_id FROM BATCHES WHERE source='raw.DEALS' ORDER BY 1"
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
                "DEAL_HISTORY",
                key = "id"
            )
        ),
        (1..=id as i64)
            .map(|n| vec![Integer(16 + n), Integer(10 * n)])
            .collect::<Vec<_>>()
    );
}

#[test]
fn edits_before_publication_are_invisible() {
    let c = start();
    stage_later(&c);
    let (draft, repair, _table) = (
        "INSERT INTO DEALS_V1 VALUES(2,18,'draft',-1,x'ff','unfinished')",
        "UPDATE DEALS_V1 SET revision=1,BUYER_ID=7,AMOUNT=20,STATUS='paid' WHERE _batch_id=2",
        "DEALS_V1",
    );
    for edit in [draft, repair] {
        c.raw.execute_batch(edit).unwrap();
        check(&c, 1);
    }
    publish(&c, 2);
    check(&c, 2);
    publish(&c, 3);
    check(&c, 3);
}
#[test]
fn published_gap_blocks_advancement() {
    {
        let c = start();
        stage_later(&c);
        let before = rows(&c.dwh, "SELECT * FROM _tq_heads ORDER BY target");
        publish(&c, 3);
        c.reject("DEAL_HISTORY", None);
        assert_eq!(
            before,
            rows(&c.dwh, "SELECT * FROM _tq_heads ORDER BY target")
        );
        assert_eq!(
            rows(&c.dwh, &format!("SELECT {} FROM {}", "id", "DEAL_HISTORY")),
            vec![vec![Integer(17)]]
        );
    }
}
