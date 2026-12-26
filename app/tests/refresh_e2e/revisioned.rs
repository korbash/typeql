//! Acceptance of §1 of materialization-refresh.md with a real producer and
//! CLI. A failed test retains the model, both databases, seed and first diff.
mod oracle;
mod reference_reads;
#[path = "../../examples/support/history.rs"]
pub(super) mod producer;
mod scheduler;
mod supplier;
mod windows;

use super::{fixture::Run, recovery, rows, Action, Case};
use oracle::Cut;
use rusqlite::types::Value::{Integer, Null, Real, Text};
pub(super) use supplier::{publish, Event};
use Event::{Deleted, Live};

pub(super) fn model() -> String {
    let source = include_str!("../../../docs/materialization-refresh.md");
    let blocks: Vec<_> = source
        .split("```lua history\n")
        .skip(1)
        .map(|block| block.split_once("```").unwrap().0)
        .take(2)
        .collect();
    assert_eq!(blocks.len(), 2);
    blocks.join("\n")
}

// Also observe the third set, including never-live keys. N must change on
// a late observation even if no current field or aggregate can change.
const KNOWN: &str = r#"
local known = identity.Deal:materialized_as{
    database="dwh", table="KNOWN_DEALS", refresh={mode="incremental"}}
known.ID = identity.Deal.id.key[1]
known.N = H:count{by=H.key}
dwh.KNOWN_DEALS = known
"#;

fn raw(source: &str) -> Case {
    let c = Case::empty(source);
    producer::schema(&c.raw);
    supplier::users(&c);
    c
}

pub(super) fn setup() -> Case {
    let c = raw(&model());
    let users = c.run("USER_HISTORY", &[]);
    assert_eq!(users.position("USERS"), 1);
    c
}

fn generation(run: &Run, batch: i64) -> &str {
    assert_eq!(run.position("DEALS"), batch as u64);
    &run.receipt
        .positions
        .iter()
        .find(|p| p.address.table == "DEALS")
        .unwrap()
        .generation
}

struct Batch {
    breaking: bool,
    events: Vec<Event>,
}

fn deliveries(c: &Case) -> Vec<Batch> {
    let mut seed = std::env::var("TYPEQL_REFRESH_TEST_SEED")
        .map(|s| s.parse::<u64>().expect("unsigned decimal seed"))
        .unwrap_or(20261215);
    c.trace(&format!("TYPEQL_REFRESH_TEST_SEED={seed}"));
    let mut next = |limit: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        ((seed >> 32) % limit) as i64
    };
    let mut start = vec![
        Live(17, 10, 1, 7, Some(100), "paid"),
        Live(18, 25, 1, 8, Some(90), "paid"),
        Live(19, 11, 2, 13, None, "paid"),
        Deleted(20, 5),
    ];
    // One large group, repeated equal amounts, nulls and multiple versions.
    for id in 21..=84 {
        let amount = (next(4) != 0).then(|| next(20) - 10);
        start.push(Live(id, 1, 1 + next(2), 7, amount, "paid"));
    }
    let mut correction = start[..3].to_vec();
    correction[0] = Live(17, 25, 1, 9, Some(0), "paid");
    correction[1] = Deleted(18, 30);
    correction[2] = Live(19, 12, 2, 13, Some(0), "pending");
    let mut empty: Vec<_> = (17..=85).map(|id| Deleted(id, 100)).collect();
    let mut late = vec![
        Live(17, 18, 2, 7, Some(95), "paid"),
        Deleted(18, 20),
        Deleted(85, 1),
        Live(20, 3, 1, 9, None, "paid"),
        Live(17, 15, 2, 7, Some(90), "paid"),
    ];
    for items in [&mut start, &mut correction, &mut empty, &mut late] {
        for i in (1..items.len()).rev() {
            items.swap(i, next(i as u64 + 1) as usize);
        }
    }
    let delta = |events| Batch {
        breaking: false,
        events,
    };
    vec![
        delta(start),
        delta(vec![Live(17, 12, 1, 7, None, "paid")]),
        delta(vec![Live(17, 13, 1, 7, Some(100), "paid")]),
        delta(vec![Deleted(17, 20)]),
        delta(late),
        delta(vec![]),
        delta(vec![]),
        Batch {
            events: correction,
            breaking: true,
        },
        delta(empty),
    ]
}

#[test]
fn raw_oracle_chooses_maximum_before_filter_and_keeps_delivering_batch() {
    let c = raw(&model());
    for (i, batch) in deliveries(&c).into_iter().enumerate() {
        publish(&c, "DEALS", i as i64 + 1, batch.breaking, &batch.events);
    }
    let cut = Cut::read(&c.raw, 7).unwrap();
    assert_eq!(cut.known[0], [Integer(17), Integer(6)]);
    assert_eq!(cut.known.len(), 69);
    assert_eq!(
        cut.history[5],
        [Integer(17), Integer(20), Integer(4), Null, Null, Null, Null]
    );
    assert_eq!(
        cut.live[0],
        [
            Integer(18),
            Integer(1),
            Integer(8),
            Real(90.),
            Text("paid".into())
        ]
    );
    assert_eq!(cut.totals.last().unwrap(), &[Integer(13), Null, Integer(1)]);
    assert_eq!(Cut::read(&c.raw, 5).unwrap(), cut);
    assert!(Cut::read(&c.raw, 9).unwrap().live.is_empty());
    publish(
        &c,
        "DEALS",
        10,
        true,
        &[Live(17, 12, 1, 7, Some(0), "paid")],
    );
    assert!(Cut::read(&c.raw, 10).unwrap_err().contains("17@12"));
}

#[test]
fn all_three_sets_and_paid_buyers_match_each_cut_and_accumulated_batches() {
    for accumulated in [false, true] {
        let c = raw(&(model() + KNOWN));
        c.run("USER_HISTORY", &[]);
        let mut previous = Cut::default();
        for (i, batch) in deliveries(&c).into_iter().enumerate() {
            let id = i as i64 + 1;
            publish(&c, "DEALS", id, batch.breaking, &batch.events);
            if accumulated && !matches!(id, 1 | 3 | 7 | 9) {
                continue;
            }
            let expected = Cut::read(&c.raw, id).unwrap();
            let history = c.run("DEAL_HISTORY", &[]);
            expected.check_history(&c, generation(&history, id));
            assert_eq!(
                history.receipt.counters.inserted as usize,
                expected.history.len() - previous.history.len()
            );
            c.run("KNOWN_DEALS", &[]);
            expected.check_known(&c);
            let live = c.run("DEALS", &[]);
            expected.check_current(&c);
            let totals = c.run("BUYER_TOTALS", &[]);
            expected.check_totals(&c);
            if previous.live == expected.live {
                assert_eq!(live.receipt.counters.written, 0);
                assert_eq!(totals.receipt.counters.written, 0);
            }
            if id == 2 {
                assert_eq!(totals.plan.action, Action::Incremental);
                assert_eq!(totals.candidates(Some("TOTAL")), 1);
            }
            previous = expected;
        }
    }
}

#[test]
fn the_next_delivery_can_reference_a_just_accepted_key() {
    let c = setup();
    publish(&c, "DEALS", 1, false, &[Live(17, 1, 1, 7, None, "paid")]);
    c.run("DEAL_HISTORY", &[]);
    c.raw
        .execute("INSERT INTO USERS_V1 VALUES(2, 14, 1, 'Buyer 14')", [])
        .unwrap();
    producer::manifest(&c.raw, "USERS", 2, false);
    let preview = c.preview("USER_HISTORY");
    assert_eq!(
        preview.request.discovery.unwrap().intervals[0].to.version,
        2
    );
    assert!(rows(&c.dwh, "SELECT id FROM USER_HISTORY WHERE id=14").is_empty());
    assert!(rows(
        &c.raw,
        "SELECT batch_id FROM BATCHES WHERE source='raw.USERS' AND batch_id=2"
    )
    .is_empty());
    c.run("USER_HISTORY", &[]);
    publish(&c, "DEALS", 2, false, &[Live(17, 2, 1, 14, None, "paid")]);
    assert_eq!(c.run("DEAL_HISTORY", &[]).position("DEALS"), 2);
}

#[test]
fn first_delta_can_be_a_single_empty_part_or_only_tombstones() {
    for events in [
        vec![],
        vec![Deleted(17, 15)],
        vec![
            Live(17, 10, 1, 7, None, "paid"),
            Live(17, 11, 1, 7, None, "paid"),
        ],
    ] {
        let c = setup();
        publish(&c, "DEALS", 1, false, &events);
        let saved = c.run("DEAL_HISTORY", &[]);
        let n = events.len() as u64;
        assert_eq!(saved.receipt.counters.inserted, n);
        assert_eq!(saved.receipt.counters.rows_after, n);
        Cut::read(&c.raw, 1)
            .unwrap()
            .check_history(&c, generation(&saved, 1));
        assert_eq!(
            c.run("DEAL_HISTORY", &[]).receipt.publication,
            saved.receipt.publication
        );
    }
}

#[test]
fn delivery_order_and_lost_acknowledgement_preserve_history() {
    let older = Live(17, 10, 1, 7, Some(42), "paid");
    let newer = Deleted(17, 20);
    for order in [[older, newer], [newer, older]] {
        let c = setup();
        publish(&c, "DEALS", 1, false, &[]);
        c.run("DEAL_HISTORY", &[]);
        c.run("DEALS", &[]);
        c.run("BUYER_TOTALS", &[]);
        for (i, event) in order.into_iter().enumerate() {
            let batch = i as i64 + 2;
            publish(&c, "DEALS", batch, false, &[event]);
            let version = || rows(&c.dwh, "PRAGMA data_version");
            let before = version();
            recovery::interrupted(&c, "DEAL_HISTORY", &[], "before_commit");
            assert_eq!(before, version());
            let committed = recovery::after_commit(&c, "DEAL_HISTORY", &[]);
            let after = version();
            let recovered = c.run("DEAL_HISTORY", &["--recover", &committed.plan.plan_id]);
            assert_eq!(recovered.receipt, committed.receipt);
            assert_eq!(after, version());
            let repeated = c.run("DEAL_HISTORY", &[]);
            assert_eq!(repeated.receipt.publication, committed.receipt.publication);
            let expected = Cut::read(&c.raw, batch).unwrap();
            expected.check_history(&c, generation(&repeated, batch));
        }
        let expected = Cut::read(&c.raw, 3).unwrap();
        let live = c.run("DEALS", &[]);
        expected.check_current(&c);
        assert_eq!(live.receipt.counters.written, 0);
        c.run("BUYER_TOTALS", &[]);
        expected.check_totals(&c);
    }
}

#[test]
fn repeated_pairs_leave_the_previous_cut_intact() {
    let initial = Live(17, 10, 1, 7, Some(100), "paid");
    let different = Live(17, 12, 1, 7, None, "paid");
    let same_again = Live(17, 13, 1, 7, Some(100), "paid");
    for bad in [
        vec![Live(17, 12, 1, 7, Some(0), "paid")],
        vec![Live(17, 12, 2, 7, None, "paid")],
        vec![Deleted(17, 12)],
        vec![Deleted(17, 15), Live(17, 15, 2, 7, None, "paid")],
        vec![same_again, same_again, Deleted(18, 5)],
        vec![initial],
        vec![same_again],
        vec![Deleted(17, 16), Deleted(17, 16)],
        vec![
            Live(17, 16, 1, 7, None, "paid"),
            Live(17, 16, 2, 7, None, "paid"),
        ],
    ] {
        let c = setup();
        publish(&c, "DEALS", 1, false, &[initial, Deleted(18, 5)]);
        publish(&c, "DEALS", 2, false, &[different, same_again]);
        let run = c.run("DEAL_HISTORY", &[]);
        let expected = Cut::read(&c.raw, 2).unwrap();
        expected.check_history(&c, generation(&run, 2));
        publish(&c, "DEALS", 3, true, &bad);
        assert!(Cut::read(&c.raw, 3).is_err());
        let version = rows(&c.dwh, "PRAGMA data_version");
        let diagnostic = c.reject("DEAL_HISTORY", None);
        for witness in [
            "repeated history pair",
            "raw.DEALS",
            "id=[17]",
            "new_revision=",
            "old_batch=",
            "old_version=",
            "new_batch=3",
            "new_version=",
        ] {
            assert!(diagnostic.contains(witness), "{diagnostic}");
        }
        assert_eq!(version, rows(&c.dwh, "PRAGMA data_version"));
        expected.check_history(&c, generation(&run, 2));
    }
}

#[test]
fn successive_definition_changes_preserve_all_source_observations() {
    let c = setup();
    publish(
        &c,
        "DEALS",
        1,
        false,
        &[
            Live(17, 1, 1, 7, Some(12), "paid"),
            Live(18, 1, 2, 7, Some(5), "paid"),
        ],
    );
    publish(
        &c,
        "DEALS",
        2,
        false,
        &[Live(17, 2, 2, 7, Some(8), "paid"), Deleted(19, 1)],
    );
    let run = c.run("DEAL_HISTORY", &[]);
    let cut = Cut::read(&c.raw, 2).unwrap();
    c.run("DEALS", &[]);
    c.run("BUYER_TOTALS", &[]);
    for (op, value) in [("max", 8.), ("min", 5.)] {
        c.revise(&model().replace(
            "dwh.BUYER_TOTALS = totals",
            &format!("totals.EXTREME = Paid.amount:{op}{{by=key}}\ndwh.BUYER_TOTALS = totals"),
        ));
        let changed = c.run("BUYER_TOTALS", &[]);
        assert_eq!(changed.plan.migration.backfill, ["EXTREME"]);
        let unchanged = c.run("BUYER_TOTALS", &[]);
        assert!(unchanged.plan.migration.backfill.is_empty());
        cut.check_history(&c, generation(&run, 2));
        cut.check_current(&c);
        cut.check_totals(&c);
        c.assert_rows(
            "BUYER_TOTALS",
            "BUYER_ID,EXTREME",
            1,
            &[vec![Integer(7), Real(value)]],
        );
    }
}

#[test]
fn a_field_of_the_current_set_is_partial_on_previously_known_keys() {
    let source = model().replace(
        "shop.User = history.User:current()",
        r#"
local live = tq.namespace("live")
shop:with_fields_in(live).User = history.User:current()
local keys = identity.User:materialized_as{
    database="dwh", table="KNOWN_USERS", refresh={mode="incremental"}}
keys.ID = identity.User.id.key[1]
keys.LIVE_NAME = identity.User:with_namespace(live).name
dwh.KNOWN_USERS = keys
"#,
    );
    let c = raw(&source);
    let read = || rows(&c.dwh, "SELECT ID,LIVE_NAME FROM KNOWN_USERS WHERE ID=7");
    c.run("USER_HISTORY", &[]);
    c.run("KNOWN_USERS", &[]);
    assert_eq!(read(), [vec![Integer(7), Text("Buyer 7".into())]]);
    publish(&c, "USERS", 2, false, &[Deleted(7, 2)]);
    c.run("USER_HISTORY", &[]);
    c.run("KNOWN_USERS", &[]);
    assert_eq!(read(), [vec![Integer(7), Null]]);
    c.raw
        .execute("INSERT INTO USERS_V1 VALUES(3,7,3,'Back')", [])
        .unwrap();
    producer::manifest(&c.raw, "USERS", 3, false);
    c.run("USER_HISTORY", &[]);
    c.run("KNOWN_USERS", &[]);
    assert_eq!(read(), [vec![Integer(7), Text("Back".into())]]);
}
