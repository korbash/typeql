//! Compare both refresh modes with a fresh fold over the supplier's cut.
use super::{generation, model, publish, raw, Action, Case, Cut, Deleted, Event, Live, KNOWN};
use rusqlite::types::Value::{self, Integer, Null, Real, Text};
use std::collections::BTreeMap;

const HISTORY_WINDOW: &str = r#"
local w = H:materialized_as{
    database="dwh", table="PREDECESSORS", refresh={mode="incremental"}}
w.id = H.key.id.key[1]
w.revision = H.revision
w.PREV_REV = H.revision:lag{partition_by=H.key, order_by=H.revision}
w.PREV_AMOUNT = H.amount:lag{partition_by=H.key, order_by=H.revision}
dwh.PREDECESSORS = w
"#;

fn ingest(c: &Case, batch: i64, events: &[Event]) -> Cut {
    publish(c, "DEALS", batch, false, events);
    let cut = Cut::read(&c.raw, batch).unwrap();
    let history = c.run("DEAL_HISTORY", &[]);
    cut.check_history(c, generation(&history, batch));
    cut
}

// Cut.history uses the BTreeMap order (key, revision), regardless of the
// arrival order. Deleted is a predecessor too, with an absent payload.
fn predecessors(cut: &Cut) -> Vec<Vec<Value>> {
    let mut last = BTreeMap::new();
    let mut expected = Vec::new();
    for row in &cut.history {
        let [Integer(id), rev, _, _, _, amount, _] = row.as_slice() else {
            panic!("unexpected state {row:?}");
        };
        let (previous, value) = last
            .insert(*id, (rev.clone(), amount.clone()))
            .unwrap_or((Null, Null));
        expected.push(vec![Integer(*id), rev.clone(), previous, value]);
    }
    expected
}

#[test]
fn inserting_between_revisions_rewrites_the_successor_but_not_current() {
    let c = raw(&(model() + KNOWN + HISTORY_WINDOW));
    c.run("USER_HISTORY", &[]);
    let unchanged = Live(17, 40, 1, 7, Some(40), "paid");
    let batches = [
        vec![Live(17, 10, 1, 7, Some(10), "paid"), Deleted(18, 30)],
        vec![Live(17, 30, 1, 7, Some(40), "paid")],
        vec![Live(17, 20, 2, 8, Some(0), "paid")],
        vec![Deleted(17, 25)],
        vec![unchanged],
        vec![],
    ];
    let mut previous = Cut::default();
    for (i, events) in batches.iter().enumerate() {
        let batch = i as i64 + 1;
        let cut = ingest(&c, batch, events);
        c.run("KNOWN_DEALS", &[]);
        cut.check_known(&c);
        let current = c.run("DEALS", &[]);
        cut.check_current(&c);
        if batch >= 3 {
            assert_eq!(cut.live, previous.live);
            assert_eq!(current.receipt.counters.written, 0);
        }

        let expected = predecessors(&cut);
        for flags in [&[][..], &["--full"]] {
            let run = c.run("PREDECESSORS", flags);
            c.assert_rows(
                "PREDECESSORS",
                "id,revision,PREV_REV,PREV_AMOUNT",
                2,
                &expected,
            );
            if flags.is_empty() && matches!(batch, 3 | 4) {
                assert_eq!(run.plan.action, Action::Incremental);
                let counts = &run.receipt.counters;
                assert_eq!((counts.inserted, counts.updated, counts.deleted), (1, 1, 0));
            }
        }
        previous = cut;
    }
}

const CURRENT_WINDOW: &str = r#"
local tracked = Paid | Deal:filter(Deal.amount:gt(90))
local lines = tracked:materialized_as{
    database="dwh", table="TRACKED", refresh={mode="incremental"}}
lines.ID = tracked.id.key[1]
lines.BUYER_ID = tracked.buyer.id.key[1]
lines.PREV_ID = tracked.id.key[1]:lag{partition_by=tracked.buyer.id.key[1], order_by=tracked.id.key[1]}
dwh.TRACKED = lines

local grand = tq.Unit:materialized_as{
    database="dwh", table="GRAND", refresh={mode="incremental"}}
grand.TOTAL = Paid.amount:sum()
grand.N = Paid.amount:count()
grand.DEALS = Paid:count()
dwh.GRAND = grand
"#;

fn check_rollup(c: &Case, cut: &Cut) {
    let mut last = BTreeMap::new();
    let mut tracked = Vec::new();
    let mut total = 0.;
    let mut values = 0;
    let mut deals = 0;
    for row in &cut.live {
        let [id, _, Integer(buyer), amount, Text(status)] = row.as_slice() else {
            panic!("unexpected current fact {row:?}");
        };
        let paid = status == "paid";
        if paid {
            deals += 1;
            if let Real(n) = amount {
                total += n;
                values += 1;
            }
        }
        if paid || matches!(amount, Real(n) if *n > 90.) {
            let prev = last.insert(*buyer, id.clone()).unwrap_or(Null);
            tracked.push(vec![id.clone(), Integer(*buyer), prev]);
        }
    }
    let count = |n| if n == 0 { Null } else { Integer(n) };
    let sum = if values == 0 { Null } else { Real(total) };
    c.assert_rows("TRACKED", "ID,BUYER_ID,PREV_ID", 1, &tracked);
    c.assert_rows(
        "GRAND",
        "TOTAL,N,DEALS",
        0,
        &[vec![sum, count(values), count(deals)]],
    );
    cut.check_totals(c);
}

#[test]
fn union_preserves_both_partitions_and_unit_survives_the_last_paid_fact() {
    let c = raw(&(model() + CURRENT_WINDOW));
    c.run("USER_HISTORY", &[]);
    let batches = [
        // 17 belongs to both arms, 18 to the amount arm only.
        vec![
            Live(17, 1, 1, 7, Some(100), "paid"),
            Live(18, 1, 2, 7, Some(91), "pending"),
            Live(19, 1, 1, 8, None, "paid"),
            Live(20, 1, 2, 7, Some(0), "paid"),
        ],
        // Moving 17 changes the predecessor of 18 and 19 without any
        // new observations of those two deals.
        vec![Live(17, 2, 2, 8, Some(100), "paid")],
        // No paid amounts remain. Buyer 7 disappears while 8 keeps a
        // NULL sum, and the count of paid facts on Unit is still one.
        vec![Deleted(20, 2), Live(17, 3, 1, 8, Some(100), "pending")],
        vec![Deleted(19, 2)],
        vec![Deleted(17, 4), Deleted(18, 2)],
    ];
    for (i, events) in batches.iter().enumerate() {
        let cut = ingest(&c, i as i64 + 1, events);
        c.run("DEALS", &[]);
        cut.check_current(&c);
        for flags in [&[][..], &["--full"]] {
            for table in ["TRACKED", "GRAND", "BUYER_TOTALS"] {
                c.run(table, flags);
            }
            check_rollup(&c, &cut);
        }
    }
}
