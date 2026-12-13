//! Real owner, CLI and SQLite frames. These deliveries formerly produced
//! a single plan larger than the maximum workspace reply.
use super::{example, fixture::Run, initial, rows, Action, Case, Deal, Integer};

fn consume(c: &Case, flags: &[&str], expected: Option<(u64, u64)>) -> Run {
    let output = c.invoke("DEALS", flags, None);
    let message = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(if expected.is_some() { 3 } else { 0 }),
        "{message}"
    );
    let run: Run = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(run.plan.continuation(), expected);
    run.plan.accept(&run.receipt).unwrap();
    if let Some((through, available)) = expected {
        assert!(
            message.contains(&format!("batch {through} of {available}")),
            "{message}"
        );
        assert!(message.contains("without --reset"), "{message}");
        assert!(message.contains("when planned"), "{message}");
        assert!(message.contains("--plan"), "{message}");
        assert_eq!(run.receipt.positions[0].version, through);
    }
    run
}

#[test]
fn long_registry_reaches_the_last_delivery_without_skipping_empty_batches() {
    let c = initial();
    let deadline = c.preview("BUYER_TOTALS").schedule.unwrap().deadline;
    let before = rows(&c.dwh, "SELECT * FROM DEALS ORDER BY ID");
    c.raw
        .execute_batch(
            "WITH RECURSIVE n(i) AS (VALUES(2) UNION ALL SELECT i+1 FROM n WHERE i<1351)
         INSERT INTO BATCHES SELECT 'raw.DEALS',i,'delta',i=513,0,1700000000+i FROM n;",
        )
        .unwrap();
    c.stage(1352, &[Deal(20, 9, Some(99), "paid")]);
    c.publish("DEALS", 1352, "delta", false);

    let first = c.preview("DEALS");
    assert_eq!(first.continuation(), Some((257, 1352)));
    let mut lower = 1;
    let mut version = 1;
    while lower < 1352 {
        let upper = (lower + 256).min(1352);
        let run = consume(&c, &[], (upper < 1352).then_some((upper, 1352)));
        let interval = &run.plan.request.discovery.as_ref().unwrap().intervals[0];
        assert_eq!(interval.from.as_ref().unwrap().version, lower);
        assert_eq!(interval.to.version, upper);
        assert_eq!(interval.batches.len() as u64, upper - lower);
        assert_eq!(run.receipt.breaking, (lower + 1..=upper).contains(&513));
        assert_eq!(run.receipt.counters.operations, u64::from(upper == 1352));
        assert_eq!(
            run.receipt.counters.written,
            run.receipt.counters.operations
        );
        version += 1;
        assert_eq!(run.receipt.publication.version, version);
        if upper < 1352 {
            assert_eq!(rows(&c.dwh, "SELECT * FROM DEALS ORDER BY ID"), before);
        }
        lower = upper;
    }
    assert_eq!(
        rows(
            &c.dwh,
            "SELECT count(*), count(DISTINCT batch_id) FROM _tq_batches WHERE target='dwh.DEALS'"
        ),
        vec![vec![Integer(1352), Integer(1352)]]
    );
    c.check_deals();
    let retry = c.run("DEALS", &[]);
    assert_eq!(retry.plan.action, Action::Verify);
    assert_eq!(retry.receipt.publication.version, version);
    let totals = c.run("BUYER_TOTALS", &[]);
    assert_eq!(totals.plan.schedule.unwrap().deadline, deadline);
    assert!(totals.receipt.breaking);
    c.check_totals();
}

#[test]
fn reset_starts_one_generation_and_contract_migration_waits_for_the_tail() {
    let mut c = initial();
    c.max_batches = Some(1);
    let model = example::model().replace(
        r#"database = "raw", table = "DEALS""#,
        r#"database = "raw", table = "DEALS_V2""#,
    );
    c.revise(&model);
    c.raw
        .execute_batch("CREATE TABLE DEALS_V2 AS SELECT * FROM DEALS")
        .unwrap();
    c.publish("DEALS_V2", 1, "snapshot", false);
    c.publish("DEALS_V2", 2, "snapshot", true);
    c.publish("DEALS_V2", 3, "delta", false);
    let reset = consume(&c, &["--reset"], Some((1, 3)));
    assert_eq!(reset.plan.action, Action::Reset);
    assert_eq!(reset.receipt.publication.version, 1);
    assert!(!reset.receipt.breaking);
    assert_eq!(reset.receipt.counters.rows_after, 7);
    let replay = consume(&c, &["--recover", &reset.plan.plan_id], Some((1, 3)));
    assert_eq!(replay.receipt, reset.receipt);
    assert!(!c.invoke("DEALS", &["--reset"], None).status.success());

    c.revise(&model.replace("allow_delete = false", "allow_delete = true"));
    let blocked = c.preview("DEALS");
    assert_eq!(blocked.action, Action::MigrationRequired);
    assert_eq!(blocked.continuation(), Some((2, 3)));
    c.revise(&model);
    let empty = consume(&c, &[], Some((2, 3)));
    assert_eq!(empty.plan.action, Action::Ingest);
    assert_eq!(
        empty.receipt.publication.generation,
        reset.receipt.publication.generation
    );
    assert_eq!(empty.receipt.counters.deleted, 7);
    assert!(empty.receipt.breaking);
    let done = consume(&c, &[], None);
    assert_eq!(done.position("DEALS_V2"), 3);
    assert_eq!(done.receipt.publication.version, 3);
    assert_eq!(done.receipt.counters.rows_after, 0);
    assert!(!done.receipt.breaking);
    // Recovering an older prefix still reports the historical tail.
    let archived = consume(&c, &["--recover", &reset.plan.plan_id], Some((1, 3)));
    assert_eq!(archived.receipt, reset.receipt);
    assert_eq!(c.preview("DEALS").action, Action::Verify);
}
