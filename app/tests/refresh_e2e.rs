//! End-to-end acceptance of the refresh contract. Like the gate, build the
//! app's debug examples before running cargo test --test integration refresh_e2e.
mod backlog;
mod candidates;
mod differential;
mod documents;
mod example;
mod expected;
mod fact_contracts;
mod fact_impact;
mod fact_migrations;
mod fallback;
mod families;
mod fixture;
mod generated;
mod history;
mod history_keys;
mod migration_equations;
mod migrations;
mod nested;
mod numeric;
mod portability;
mod producer;
mod recovery;
mod reader_contracts;
mod release;
mod revisioned;
mod singleton;

use fixture::{rows, Case, Deal};
use rusqlite::types::Value::{Integer, Null, Real};
use typeql_protocol::refresh::Action;

const BEFORE: &[Deal] = &[
    Deal(17, 7, Some(100), "pending"),
    Deal(18, 7, Some(40), "paid"),
    Deal(19, 8, Some(50), "paid"),
    Deal(20, 9, Some(60), "paid"),
    Deal(21, 10, Some(5), "cancelled"),
    Deal(22, 11, Some(20), "paid"),
    Deal(23, 11, Some(40), "paid"),
];

fn initial() -> Case {
    let c = Case::new(&example::model());
    c.users(7..=12);
    c.ingest(1, false, BEFORE);
    let initial = c.run("BUYER_TOTALS", &[]);
    assert_eq!(initial.plan.action, Action::Initial);
    c.check_totals();
    c
}

#[test]
fn documented_buyers_patch_and_breaking_move() {
    // The two cuts of materialization-refresh-example.md use batches 1 and 2.
    let c = initial();
    c.stage(
        2,
        &[
            Deal(17, 7, Some(100), "paid"),
            Deal(19, 8, Some(50), "refunded"),
            Deal(20, 9, Some(70), "paid"),
            Deal(21, 10, Some(9), "cancelled"),
            Deal(22, 11, Some(30), "paid"),
            Deal(23, 11, Some(30), "paid"),
            Deal(24, 12, None, "paid"),
        ],
    );
    // Loading the rows without a registry entry must have no effect.
    let hidden = c.run("DEALS", &[]);
    assert_eq!(hidden.position("DEALS_HISTORY"), 1);
    c.check_deals();
    c.publish("DEALS", 2, false);
    let deals = c.run("DEALS", &[]);
    c.check_deals();
    let snapshot = || rows(&c.dwh, "SELECT * FROM BUYER_TOTALS ORDER BY BUYER_ID");
    let changes = || {
        rows(
            &c.dwh,
            "SELECT * FROM BUYER_TOTALS_CHANGES ORDER BY version,old_BUYER_ID,new_BUYER_ID",
        )
    };
    let before = (snapshot(), changes());
    assert_eq!(c.preview("BUYER_TOTALS").action, Action::Incremental);
    assert_eq!((snapshot(), changes()), before);
    for failure in ["before_prepare", "during_prepare", "before_commit"] {
        c.reject("BUYER_TOTALS", Some(failure));
        assert_eq!((snapshot(), changes()), before, "{failure}");
    }
    let run = c.run("BUYER_TOTALS", &[]);
    assert_eq!(run.position("DEALS"), deals.receipt.publication.version);
    assert_eq!(run.candidates(None), 3);
    assert_eq!(run.candidates(Some("DEALS")), 3);
    assert_eq!(run.candidates(Some("TOTAL")), 5);
    candidates::verify(&c, &run, Some((&[7, 8, 12], &[7, 8, 9, 11, 12])));
    let counts = &run.receipt.counters;
    assert_eq!((counts.inserted, counts.updated, counts.deleted), (1, 2, 1));
    assert_eq!((counts.rows_before, counts.rows_after), (4, 4));
    c.check_totals();
    assert_eq!(
        rows(
            &c.dwh,
            &format!(
                "SELECT coalesce(old_BUYER_ID,new_BUYER_ID),was_present,is_present,
                old_TOTAL,new_TOTAL,old_DEALS,new_DEALS
         FROM BUYER_TOTALS_CHANGES WHERE version={} ORDER BY 1",
                run.receipt.publication.version
            )
        ),
        vec![
            vec![
                Integer(7),
                Integer(1),
                Integer(1),
                Real(40.),
                Real(140.),
                Integer(1),
                Integer(2)
            ],
            vec![
                Integer(8),
                Integer(1),
                Integer(0),
                Real(50.),
                Null,
                Integer(1),
                Null
            ],
            vec![
                Integer(9),
                Integer(1),
                Integer(1),
                Real(60.),
                Real(70.),
                Integer(1),
                Integer(1)
            ],
            vec![
                Integer(12),
                Integer(0),
                Integer(1),
                Null,
                Null,
                Null,
                Integer(1)
            ],
        ]
    );
    assert_eq!(
        rows(
            &c.dwh,
            &format!(
                "SELECT changed_TOTAL, changed_DEALS FROM BUYER_TOTALS_CHANGES
         WHERE version={} AND new_BUYER_ID=9",
                run.receipt.publication.version
            )
        ),
        vec![vec![Integer(1), Integer(0)]]
    );
    let applied = (snapshot(), changes());
    c.run("DEALS", &[]);
    c.run("BUYER_TOTALS", &[]);
    assert_eq!((snapshot(), changes()), applied);

    c.ingest(3, true, &[Deal(17, 9, Some(100), "paid")]);
    let moved = c.run("BUYER_TOTALS", &[]);
    assert!(moved.receipt.breaking);
    assert_eq!(moved.candidates(None), 2);
    assert_eq!(moved.candidates(Some("DEALS")), 2);
    assert_eq!(moved.candidates(Some("TOTAL")), 2);
    candidates::verify(&c, &moved, Some((&[7, 9], &[7, 9])));
    assert_eq!(moved.receipt.counters.updated, 2);
    c.check_totals();
    let journal = changes();
    let full = c.run("BUYER_TOTALS", &["--full"]);
    assert_eq!(full.plan.action, Action::Full);
    c.check_totals();
    assert_eq!(
        changes(),
        journal,
        "equal full rewrite emitted a logical delta"
    );
}

#[test]
fn cancelled_changes_collapse_even_through_an_unknown_reference() {
    let c = initial();
    let state = || {
        (
            rows(&c.dwh, "SELECT * FROM DEALS ORDER BY ID"),
            rows(
                &c.dwh,
                "SELECT * FROM DEALS_CHANGES ORDER BY version,new_ID",
            ),
            rows(&c.dwh, "SELECT * FROM BUYER_TOTALS ORDER BY BUYER_ID"),
            rows(
                &c.dwh,
                "SELECT * FROM BUYER_TOTALS_CHANGES ORDER BY version,new_BUYER_ID",
            ),
        )
    };
    let initial = state();
    for (batch, events) in [
        (2, &[][..]),
        (3, &[Deal(20, 9, None, "paid"), BEFORE[3]][..]),
    ] {
        let input = c.ingest(batch, false, events);
        let totals = c.run("BUYER_TOTALS", &[]);
        assert_eq!(totals.position("DEALS"), input.receipt.publication.version);
        assert_eq!(state(), initial);
        c.check_totals();
    }
    // An unknown buyer is not an acceptance error: the transient state is
    // accepted into history and the collapsed interval is still empty.
    let input = c.ingest(4, false, &[Deal(20, 99, Some(60), "pending"), BEFORE[3]]);
    let totals = c.run("BUYER_TOTALS", &[]);
    assert_eq!(totals.position("DEALS"), input.receipt.publication.version);
    assert_eq!(state(), initial);
    c.check_totals();
}

#[test]
fn neither_direction_of_a_reference_gates_acceptance() {
    let c = initial();
    let state = || {
        (
            rows(&c.dwh, "SELECT * FROM USERS ORDER BY ID"),
            rows(&c.dwh, "SELECT * FROM DEALS ORDER BY ID"),
            rows(
                &c.dwh,
                "SELECT * FROM _tq_publications ORDER BY target,version",
            ),
        )
    };
    let before = state();
    // Families are accepted independently: neither an unknown buyer nor a
    // deleted target with live referrers rejects a batch.
    c.stage(2, &[Deal(18, 99, Some(40), "paid")]);
    c.publish("DEALS", 2, true);
    c.run("DEALS", &[]);
    let check = || {
        c.run("BUYER_TOTALS", &[]);
        // Independent current-state oracles. A missing target preserves the
        // deal, but the metric on that target has no value or group.
        c.compare("DEALS", fixture::DEAL_COLUMNS, 1,
            "SELECT d.ID,u.ID,d.AMOUNT,d.STATUS,d.VERSION FROM live_deals d LEFT JOIN live_users u ON u.ID=d.BUYER_ID");
        c.compare("BUYER_TOTALS","BUYER_ID,TOTAL,DEALS",1,
            "SELECT u.ID,SUM(d.AMOUNT),COUNT(*) FROM live_deals d JOIN live_users u ON u.ID=d.BUYER_ID WHERE d.STATUS='paid' GROUP BY u.ID");
    };
    check();
    assert_eq!(
        rows(&c.dwh, "SELECT BUYER_ID FROM DEALS WHERE ID=18"),
        vec![vec![Null]]
    );
    c.delete("USERS", 2, 7);
    c.publish("USERS", 2, true);
    c.run("USERS", &[]);
    assert!(rows(&c.dwh, "SELECT ID FROM USERS WHERE ID=7").is_empty());
    c.run("DEALS", &[]);
    check();
    assert_ne!(state(), before);
    c.raw
        .execute_batch("INSERT INTO USERS_V1(_batch_id,id) VALUES (3,7),(3,99)")
        .unwrap();
    c.publish("USERS", 3, false);
    c.run("USERS", &[]);
    c.run("DEALS", &[]);
    check();
    c.check_deals();
    c.check_totals();
}

#[test]
fn additive_slot_and_changed_formula_backfill_once_on_the_same_cut() {
    let c = initial();
    let source = |op| {
        example::model().replace(
            "dwh.BUYER_TOTALS = totals",
            &format!("totals.EXTREME = Paid.amount:{op}{{by = key}}\ndwh.BUYER_TOTALS = totals"),
        )
    };
    for (op, added) in [("max", true), ("min", false)] {
        c.revise(&source(op));
        let plan = c.preview("BUYER_TOTALS");
        assert_eq!(plan.action, Action::Incremental);
        assert_eq!(plan.migration.backfill, ["EXTREME"]);
        if added {
            assert_eq!(plan.migration.added, ["EXTREME"]);
        } else {
            assert!(plan.migration.added.is_empty());
        }
        let run = c.run("BUYER_TOTALS", &[]);
        assert_eq!(run.plan.migration, plan.migration);
        c.compare(
            "BUYER_TOTALS",
            "BUYER_ID,TOTAL,DEALS,EXTREME",
            1,
            &format!(
                "SELECT BUYER_ID,SUM(AMOUNT),COUNT(*),{op}(AMOUNT)
                 FROM live_deals WHERE STATUS='paid' GROUP BY BUYER_ID"
            ),
        );
        let rows_before_retry = rows(&c.dwh, "SELECT * FROM BUYER_TOTALS ORDER BY BUYER_ID");
        let verified = c.run("BUYER_TOTALS", &[]);
        assert!(verified.plan.migration.backfill.is_empty());
        assert_eq!(
            rows(&c.dwh, "SELECT * FROM BUYER_TOTALS ORDER BY BUYER_ID"),
            rows_before_retry
        );
    }
}
