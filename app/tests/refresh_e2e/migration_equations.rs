//! A new column may already have a value implied by a retained equation.
use super::fixture::{rows, Case};
use typeql_protocol::refresh::Action;

const MODEL: &str = r#"
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)
local history=tq.namespace("history")
local State=tq.history{id=tq.Integer,revision=tq.Integer}
local V=State(1)
V:declare("memo", tq.Number | nil)
V:declare("discount", tq.Number | nil)
history.Sale=tq.one_of{V, State("deleted")}
local H=history.Sale
local h=H:materialized_as{database="dwh",table="FEED_HISTORY",changes={input={database="raw",table="FEED"}}}
h.id=H.key.id.key[1]
h.revision=H.revision
h.VERSION=H.version
h.GENERATION=H.batch.generation
h.BATCH_ID=H.batch.batch_id
h.MEMO = H.memo
h.DISCOUNT = H.discount
dwh.FEED_HISTORY=h
shop.Sale=H:current()
local Sale=shop.Sale

local sales = Sale:materialized_as{
    database="dwh", table="SALES", refresh={mode="incremental"}}
sales.ID = Sale.id.key[1]
sales.VERSION = Sale.version
"#;

fn model(bindings: &str) -> String {
    format!("{MODEL}{bindings}\ndwh.SALES=sales\n")
}
fn start(source: &str) -> Case {
    let c = Case::new(source);
    c.family("FEED", &[("MEMO", "REAL", "memo"), ("DISCOUNT", "REAL", "discount")]);
    c.raw
        .execute_batch("INSERT INTO FEED_V1(_batch_id,id,MEMO) VALUES(1,17,5)")
        .unwrap();
    c.publish("FEED", 1, false);
    c.run("SALES", &[]);
    c
}
fn initial(column: &str, binding: &str, value: i64) -> Case {
    let c = start(&model(binding));
    assert_eq!(
        rows(
            &c.dwh,
            &format!("SELECT CAST({column} AS INTEGER) FROM SALES")
        ),
        [vec![rusqlite::types::Value::Integer(value)]]
    );
    c
}

#[test]
fn a_retained_equation_prevents_an_unverified_null_in_either_direction() {
    for (column, binding, value) in [
        ("PLUS", "sales.PLUS = Sale.memo + 1", 6),
        ("MEMO", "sales.MEMO = Sale.memo", 5),
    ] {
        let c = initial(column, binding, value);
        c.revise(&model("sales.PLUS = Sale.memo + 1\nsales.MEMO = Sale.memo"));
        let changed = c.run("SALES", &[]);
        assert_eq!(changed.plan.action, Action::Incremental);
        assert_eq!(
            rows(&c.dwh, "SELECT CAST(MEMO AS INTEGER) FROM SALES"),
            [vec![rusqlite::types::Value::Integer(5)]]
        );
        assert_eq!(c.run("SALES", &["--full"]).receipt.counters.updated, 0);
    }
}

#[test]
fn a_retained_membership_test_can_require_a_nonnull_value() {
    for binding in [
        "local Present = Sale:filter(Sale.memo:is_not(nil))\n\
         sales.FLAG = Sale:case{{Sale:is(Present), 1}, default=0}",
        "local Present = Sale.memo:defined()\n\
         sales.FLAG = Sale:case{{Sale:is_not(Present), 0}, default=1}",
    ] {
        let c = initial("FLAG", binding, 1);
        c.revise(&model(&format!("{binding}\nsales.MEMO = Sale.memo")));
        let changed = c.run("SALES", &[]);
        assert_eq!(changed.plan.action, Action::Incremental);
        assert_eq!(
            rows(&c.dwh, "SELECT CAST(MEMO AS INTEGER) FROM SALES"),
            [vec![rusqlite::types::Value::Integer(5)]]
        );
        assert_eq!(c.run("SALES", &["--full"]).receipt.counters.updated, 0);
    }
}

#[test]
fn reading_the_old_version_in_a_new_predicate_does_not_constrain_the_new_value() {
    let c = initial("PLUS", "sales.PLUS = Sale.memo + 1", 6);
    c.revise(&model(
        "sales.PLUS = Sale.memo + 1\nsales.DISCOUNT = Sale.discount",
    ));
    let run = c.run("SALES", &[]);
    assert_eq!(run.plan.action, Action::Incremental);
    assert_eq!(run.plan.migration.added, ["DISCOUNT"]);
    assert_eq!(
        rows(
            &c.dwh,
            "SELECT ID FROM SALES WHERE PLUS=6 AND VERSION=1 AND DISCOUNT IS NULL"
        ),
        vec![vec![rusqlite::types::Value::Integer(17)]]
    );
}

#[test]
fn filtered_membership_backfills_a_previously_unstored_property() {
    let filtered = |bindings: &str| {
        model(bindings).replace(
            "local sales = Sale:materialized_as",
            "local Present = Sale:filter(Sale.memo:is_not(nil))\nlocal sales = Present:materialized_as",
        )
    };
    let c = start(&filtered(""));
    // The column deliberately uses the wider nullable declaration on Sale.
    c.revise(&filtered("sales.MEMO = Sale.memo"));
    let changed = c.run("SALES", &[]);
    assert_eq!(changed.plan.action, Action::Incremental);
    assert_eq!(
        rows(&c.dwh, "SELECT CAST(MEMO AS INTEGER) FROM SALES"),
        [vec![rusqlite::types::Value::Integer(5)]]
    );

    c.revise(&filtered(
        "sales.MEMO = Sale.memo\nsales.DISCOUNT = Sale.discount",
    ));
    let run = c.run("SALES", &[]);
    assert_eq!(run.plan.action, Action::Incremental);
    assert_eq!(run.plan.migration.added, ["DISCOUNT"]);
    assert_eq!(
        rows(&c.dwh, "SELECT ID FROM SALES WHERE DISCOUNT IS NULL"),
        vec![vec![rusqlite::types::Value::Integer(17)]]
    );
}
