//! A generation boundary preserves superseded revisions and Deleted, even
//! though neither appears in the current materialization.
use super::{managed, rows, Action, Case, Run};
use crate::refresh_e2e::{
    recovery::after_commit,
    revisioned::{
        model, publish, setup,
        Event::{Deleted, Live},
    },
};

const HISTORY: &str = "DEAL_HISTORY";

fn accepted() -> Case {
    let c = setup();
    publish(
        &c,
        "DEALS",
        1,
        false,
        &[
            Live(17, 10, 1, 7, Some(100), "paid"),
            Live(18, 30, 2, 8, Some(40), "paid"),
        ],
    );
    c.run(HISTORY, &[]);
    publish(&c, "DEALS", 2, false, &[Deleted(17, 20)]);
    c.run(HISTORY, &[]);
    c
}

fn move_input(c: &Case) {
    let source = model();
    let next = source.replace(
        r#"database = "raw", table = "DEALS""#,
        r#"database = "raw", table = "RESTARTED""#,
    );
    assert_ne!(source, next);
    c.revise(&next);
}

#[test]
fn new_generation_preserves_all_transferred_pairs_and_recovers_old_receipts() {
    let c = accepted();
    let old = c.run(HISTORY, &[]).receipt;
    let retained = || {
        rows(
            &c.dwh,
            "SELECT id,revision,GENERATION,BATCH_ID,VERSION,BUYER_ID,AMOUNT,STATUS FROM DEAL_HISTORY WHERE revision <= 30 ORDER BY id, revision",
        )
    };
    let previous = retained();
    assert_eq!(previous.len(), 3);
    move_input(&c);
    publish(
        &c,
        "RESTARTED",
        1,
        false,
        &[Live(18, 31, 1, 9, Some(50), "paid")],
    );
    let before = managed(&c);
    let interrupted = c.invoke(HISTORY, &["--reset"], Some("before_commit"));
    assert!(!interrupted.status.success(), "{interrupted:?}");
    assert!(
        String::from_utf8_lossy(&interrupted.stderr).contains("interrupted before_commit"),
        "{interrupted:?}"
    );
    assert_eq!(managed(&c), before);

    let result = after_commit(&c, HISTORY, &["--reset"]);
    assert_eq!(result.plan.action, Action::Reset);
    assert_ne!(
        result.receipt.publication.generation,
        old.publication.generation
    );
    assert_eq!(result.receipt.counters.rows_before, 3);
    assert_eq!(result.receipt.counters.inserted, 1);
    assert_eq!(result.receipt.counters.rows_after, 4);
    assert_eq!(retained(), previous);
    let after = managed(&c);
    // The old receipt reports its original count, not the size of the new head.
    let recovered = c.invoke(HISTORY, &["--recover", &old.plan_id], None);
    assert!(recovered.status.success(), "{recovered:?}");
    let run: Run = serde_json::from_slice(&recovered.stdout).unwrap();
    run.plan.accept(&run.receipt).unwrap();
    assert_eq!(run.receipt, old);
    assert_eq!(managed(&c), after);
    assert_eq!(c.run(HISTORY, &[]).plan.action, Action::Verify);
}

#[test]
fn reset_requires_explicit_dependent_rebuilds_and_archives_their_old_cuts() {
    let c = accepted();
    let deals = c.run("DEALS", &[]);
    let totals = c.run("BUYER_TOTALS", &[]);
    let before = managed(&c);
    assert!(!c.invoke(HISTORY, &["--reset"], None).status.success());
    move_input(&c);
    publish(
        &c,
        "RESTARTED",
        1,
        true,
        &[Live(18, 31, 1, 7, Some(50), "paid")],
    );
    c.reject(HISTORY, None);
    assert_eq!(managed(&c), before);
    c.run(HISTORY, &["--reset"]);
    for (name, old) in [("DEALS", deals), ("BUYER_TOTALS", totals)] {
        let prior = &old.receipt.publication;
        let before = managed(&c);
        assert_eq!(c.preview(name).action, Action::FullRequired);
        c.reject(name, None);
        assert_eq!(managed(&c), before);
        let old_rows = rows(&c.dwh, &format!("SELECT * FROM {name} ORDER BY 1"));
        let rebuilt = c.run(name, &["--full"]);
        assert_eq!(rebuilt.plan.action, Action::Reset);
        assert_ne!(rebuilt.receipt.publication.generation, prior.generation);
        assert_eq!(rebuilt.receipt.predecessor.as_ref(), Some(prior));
        assert_eq!(
            rows(
                &c.dwh,
                &format!(
                    "SELECT * FROM \"_tq_archive_{}\" ORDER BY 1",
                    prior.generation
                )
            ),
            old_rows
        );
    }
    assert_eq!(
        rows(&c.dwh, "SELECT COUNT(*) FROM DEAL_HISTORY")[0][0],
        rusqlite::types::Value::Integer(4)
    );
}

#[test]
fn reset_keeps_every_state_absent_from_the_delta() {
    let c = accepted();
    move_input(&c);
    publish(&c, "RESTARTED", 1, false, &[Deleted(17, 21)]);
    let reset = c.run(HISTORY, &["--reset"]);
    assert_eq!(reset.receipt.counters.rows_after, 4);
    assert_eq!(reset.receipt.counters.inserted, 1);
    assert_eq!(
        rows(&c.dwh, "SELECT id FROM DEAL_HISTORY WHERE id=18").len(),
        1
    );
    publish(&c, "RESTARTED", 2, true, &[Deleted(17, 20)]);
    assert!(!c.invoke(HISTORY, &[], None).status.success());
}

#[test]
fn replacing_a_deleted_key_blocks_release_even_without_an_expected_id() {
    let c = accepted();
    publish(&c, "DEALS", 3, false, &[Deleted(19, 7)]);
    c.run(HISTORY, &[]);
    c.run("DEALS", &[]);
    c.run("BUYER_TOTALS", &[]);
    let inspect = || c.invoke_refresh("--verify-release", &[], None);
    let ready = inspect();
    assert!(ready.status.success(), "{ready:?}");
    let live = rows(&c.dwh, "SELECT * FROM DEALS ORDER BY ID");
    assert_eq!(
        c.dwh
            .execute(
                "UPDATE DEAL_HISTORY SET id = 99 WHERE id = 19 AND revision = 7 AND VERSION IS NULL",
                [],
            )
            .unwrap(),
        1
    );
    assert_eq!(rows(&c.dwh, "SELECT * FROM DEALS ORDER BY ID"), live);
    let blocked = inspect();
    assert!(
        !blocked.status.success() && blocked.stdout.is_empty(),
        "{blocked:?}"
    );
}

#[test]
fn new_batch_witnesses_are_checked_after_reset() {
    let c = accepted();
    move_input(&c);
    publish(
        &c,
        "RESTARTED",
        1,
        false,
        &[Deleted(17, 21), Live(18, 31, 2, 8, Some(40), "paid")],
    );
    c.run(HISTORY, &["--reset"]);
    c.run("DEALS", &[]);
    c.run("BUYER_TOTALS", &[]);
    let inspect = || c.invoke_refresh("--verify-release", &[], None);
    let ready = inspect();
    assert!(ready.status.success(), "{ready:?}");
    assert_eq!(c.dwh.execute(
        "UPDATE DEAL_HISTORY__typeql_batches SET BREAKING = 1 WHERE BATCH_ID = 1 AND BREAKING = 0 AND GENERATION IN (SELECT GENERATION FROM DEAL_HISTORY WHERE revision=21)",
        [],
    ).unwrap(), 1);
    let blocked = inspect();
    assert!(
        !blocked.status.success() && blocked.stdout.is_empty(),
        "{blocked:?}"
    );
}

#[test]
fn introducing_a_new_version_preserves_the_original_branches() {
    let c = accepted();
    let retained = || {
        rows(
            &c.dwh,
            "SELECT id, revision, VERSION, GENERATION, BATCH_ID, BUYER_ID, AMOUNT, STATUS
         FROM DEAL_HISTORY ORDER BY id, revision",
        )
    };
    let before = retained();
    let next = model()
        .replace(
            r#"history.Deal = tq.one_of{V1, V2, DealState("deleted")}"#,
            r#"local V3 = DealState(3)
V3:declare("buyer", identity.User)
V3:declare("amount", tq.Number | nil)
V3:declare("status", tq.String)
V3:declare("currency", tq.String)
history.Deal = tq.one_of{V1, V2, V3, DealState("deleted")}"#,
        )
        .replace(
            "states.STATUS = H.status",
            "states.STATUS = H.status\nstates.CURRENCY = H.currency",
        );
    assert!(next.contains("states.CURRENCY") && next.contains("local V3"));
    c.revise(&next);
    let publication = c.run(HISTORY, &[]);
    assert_eq!(publication.plan.action, Action::Ingest);
    assert_eq!(publication.plan.migration.added, ["CURRENCY"]);
    assert!(publication.plan.migration.transitions);
    assert_eq!(retained(), before);
    assert!(rows(
        &c.dwh,
        "SELECT id FROM DEAL_HISTORY WHERE CURRENCY IS NOT NULL"
    )
    .is_empty());
}
