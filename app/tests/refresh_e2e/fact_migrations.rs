use super::fixture::{rows, Case, Run};
use rusqlite::types::Value;
use std::collections::BTreeMap;
use typeql_protocol::refresh::Action;

#[path = "revisioned/reset.rs"]
mod reset;
// receipts and the previous definition. No table name is tied to a generation.
fn managed(c: &Case) -> BTreeMap<String, Vec<Vec<Value>>> {
    let schema = rows(
        &c.dwh,
        "SELECT type,name,sql FROM sqlite_schema ORDER BY type,name",
    );
    let mut state = BTreeMap::new();
    for object in &schema {
        let [Value::Text(kind), Value::Text(name), _] = object.as_slice() else {
            panic!("unexpected schema object: {object:?}");
        };
        if kind == "table" {
            state.insert(
                name.clone(),
                rows(&c.dwh, &format!("SELECT * FROM \"{name}\"")),
            );
        }
    }
    state.insert("sqlite_schema".to_owned(), schema);
    state
}

use super::revisioned::{
    model, producer, publish, setup,
    Event::{Deleted, Live},
};
use Value::{Integer, Null, Real};

fn original() -> Case {
    let c = setup();
    publish(
        &c,
        "DEALS",
        1,
        false,
        &[
            Live(17, 1, 1, 7, Some(12), "paid"),
            Live(17, 2, 2, 7, Some(18), "paid"),
            Deleted(18, 1),
        ],
    );
    c.run("DEAL_HISTORY", &[]);
    c
}

fn reject_atomically(c: &Case) {
    let before = managed(c);
    c.reject("DEAL_HISTORY", None);
    assert_eq!(managed(c), before);
}

fn expanded(c: &Case) {
    c.revise(
        &model()
            .replace(
                "local V1, V2 = DealState(1), DealState(2)",
                "local V1, V2, V3 = DealState(1), DealState(2), DealState(3)",
            )
            .replace("ipairs{V1, V2}", "ipairs{V1, V2, V3}")
            .replace(
                "history.Deal = tq.one_of{V1, V2,",
                "V3:declare('discount', tq.Number | nil)\nhistory.Deal = tq.one_of{V1, V2, V3,",
            )
            .replace(
                "dwh.DEAL_HISTORY =",
                "states.DISCOUNT = H.discount\ndwh.DEAL_HISTORY =",
            ),
    );
    let [buyer, amount, status] = producer::DEAL else {
        unreachable!()
    };
    let discount = ("DISCOUNT", "REAL", "discount");
    c.format("DEALS", 3, &[*buyer, *amount, *status, discount]);
    c.raw
        .execute_batch("INSERT INTO DEALS_V3 VALUES(2,17,3,7,30,'paid',5)")
        .unwrap();
    producer::manifest(&c.raw, "DEALS", 2, false);
}

#[test]
fn nullable_addition_keeps_the_old_format_and_continues_with_a_delta() {
    let c = original();
    expanded(&c);
    let before = managed(&c);
    c.reject("DEAL_HISTORY", Some("before_commit"));
    assert_eq!(managed(&c), before);
    let next = c.run("DEAL_HISTORY", &[]);
    assert_eq!(next.plan.migration.added, ["DISCOUNT"]);
    assert_eq!(next.receipt.counters.inserted, 1);
    publish(&c, "DEALS", 3, false, &[Live(17, 4, 1, 7, Some(37), "paid")]);
    c.run("DEAL_HISTORY", &[]);
    assert_eq!(
        rows(
            &c.dwh,
            "SELECT AMOUNT,DISCOUNT FROM DEAL_HISTORY ORDER BY id,revision"
        ),
        [
            vec![Real(12.), Null],
            vec![Real(18.), Null],
            vec![Real(30.), Real(5.)],
            vec![Real(37.), Null],
            vec![Null, Null]
        ]
    );
    assert_eq!(c.run("DEAL_HISTORY", &[]).plan.action, Action::Verify);
}

#[test]
fn a_reader_can_switch_to_a_new_copy_of_the_physical_fact_key() {
    let c = original();
    c.run("DEALS", &[]);
    let copy = model().replace(
        "dwh.DEAL_HISTORY =",
        "states.OTHER_ID=H.key.id.key[1]\ndwh.DEAL_HISTORY =",
    );
    c.revise(&copy);
    let run = c.run("DEAL_HISTORY", &[]);
    assert_eq!(run.plan.migration.copies["OTHER_ID"], "id");
    assert_eq!(
        rows(
            &c.dwh,
            "SELECT OTHER_ID FROM DEAL_HISTORY ORDER BY id,revision"
        ),
        [vec![Integer(17)], vec![Integer(17)], vec![Integer(18)]]
    );
    assert_eq!(c.run("DEALS", &[]).receipt.counters.written, 0);
}

#[test]
fn changing_the_id_metric_requires_an_explicit_new_history() {
    let c = original();
    c.revise(
        &model()
            .replace("history.Deal ", "history.Order ")
            .replace("history.Deal.", "history.Order.")
            .replace("= history.Deal\n", "= history.Order\n"),
    );
    reject_atomically(&c);
}

#[test]
fn retained_equations_cannot_be_renamed_or_lost_even_on_a_break() {
    for change in ["states.VALUE=H.amount", "states.AMOUNT=H.status"] {
        let c = original();
        c.revise(&model().replace("states.AMOUNT = H.amount", change));
        publish(&c, "DEALS", 2, true, &[Live(17, 3, 1, 8, Some(3), "paid")]);
        reject_atomically(&c);
    }
}

#[test]
fn independent_roots_may_use_the_same_key_and_revision() {
    let c = setup();
    publish(&c, "DEALS", 1, false, &[Live(7, 1, 1, 7, None, "paid")]);
    c.run("DEAL_HISTORY", &[]);
    for target in ["USER_HISTORY", "DEAL_HISTORY"] {
        assert_eq!(
            rows(
                &c.dwh,
                &format!("SELECT count(*) FROM {target} WHERE id=7 AND revision=1")
            ),
            [vec![Integer(1)]]
        );
    }
}

#[test]
fn reset_cannot_redeliver_a_live_or_deleted_pair() {
    for repeat in [
        Live(17, 1, 1, 7, Some(12), "paid"),
        Live(18, 1, 2, 8, Some(5), "paid"),
        Deleted(17, 1),
    ] {
        let c = original();
        c.revise(&model().replace(
            r#"database = "raw", table = "DEALS""#,
            r#"database = "raw", table = "RESTARTED""#,
        ));
        publish(&c, "RESTARTED", 1, true, &[repeat]);
        let before = managed(&c);
        let refused = c.invoke("DEAL_HISTORY", &["--reset"], None);
        assert!(!refused.status.success());
        assert_eq!(managed(&c), before);
        assert!(rows(
            &c.raw,
            "SELECT batch_id FROM BATCHES WHERE source='raw.RESTARTED'"
        )
        .is_empty());
    }
}
