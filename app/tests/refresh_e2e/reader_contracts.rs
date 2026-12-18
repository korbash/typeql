use super::{
    revisioned::{model, publish, Event::Live},
    rows, Action, Case, Integer,
};

fn setup(alias: &str) -> Case {
    let c = super::revisioned::setup();
    c.revise(&format!("{}\n{alias}", model()));
    c
}

const STRICT: &str = r#"
local n = tq.namespace("ledger")
n.Entry = tq.dimension()
local E = n.Entry:with_namespace(n)
E:declare("id", tq.Integer, {inverse=true})
E:declare("amount", tq.Number)
local t = n.Entry:materialized_as{database="dwh",table="DEALS",key={"ID"}}
t.ID = E.id
t.AMOUNT = E.amount
dwh.ENTRIES = t
"#;

#[test]
fn check_actual_values_before_publishing_a_stricter_read() {
    let c = setup(STRICT);
    publish(&c, "DEALS", 1, false, &[Live(1, 1, 1, 7, Some(0), "paid")]);
    c.run("DEAL_HISTORY", &[]);
    let first = c.run("DEALS", &[]);
    assert_eq!(first.plan.jobs.last().unwrap().id, "read_contracts");
    publish(
        &c,
        "DEALS",
        2,
        false,
        &[
            Live(1, 2, 1, 7, Some(9), "paid"),
            Live(2, 1, 1, 7, None, "paid"),
        ],
    );
    c.run("DEAL_HISTORY", &[]);
    let failure = c.reject("DEALS", None);
    assert!(failure.contains("missing AMOUNT"), "{failure}");
    assert_eq!(rows(&c.dwh, "SELECT ID FROM DEALS"), [vec![Integer(1)]]);
    assert_eq!(
        rows(&c.dwh, "SELECT COUNT(*) FROM DEALS WHERE AMOUNT=0"),
        [vec![Integer(1)]]
    );
    publish(&c, "DEALS", 3, false, &[Live(2, 2, 1, 7, Some(1), "paid")]);
    c.run("DEAL_HISTORY", &[]);
    let fixed = c.run("DEALS", &[]);
    assert_eq!(fixed.plan.action, Action::Incremental);
    assert_eq!(fixed.receipt.publication.version, 2);
    assert_eq!(fixed.receipt.counters.rows_after, 2);
}

#[test]
fn a_new_reader_cannot_inherit_an_unchecked_publication() {
    let c = setup("");
    publish(&c, "DEALS", 1, false, &[Live(1, 1, 1, 7, None, "paid")]);
    c.run("DEAL_HISTORY", &[]);
    c.run("DEALS", &[]);
    c.revise(&format!("{}\n{STRICT}", model()));
    assert_eq!(c.preview("DEALS").action, Action::FullRequired);
    let result = c.invoke("DEALS", &["--full"], None);
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("missing AMOUNT"),
        "{result:?}"
    );
}

#[test]
fn history_checks_a_cross_column_condition_even_for_a_late_revision() {
    let c = setup(
        r#"
local n=tq.namespace("ledger")
n.Entry=tq.dimension()
local E=n.Entry:with_namespace(n)
E:declare("id",tq.Integer)
E:declare("revision",tq.Integer)
E:declare("status",tq.String | nil)
E:declare("amount",tq.Number,{when=E.status:eq("paid")})
local t=n.Entry:materialized_as{database="dwh",table="DEAL_HISTORY",key={"id","revision"}}
t.id=E.id
t.revision=E.revision
t.STATUS=E.status
t.AMOUNT=E.amount
dwh.ENTRIES=t
"#,
    );
    publish(&c, "DEALS", 1, false, &[Live(1, 9, 1, 7, Some(1), "paid")]);
    c.run("DEAL_HISTORY", &[]);
    publish(
        &c,
        "DEALS",
        2,
        false,
        &[Live(1, 3, 1, 7, Some(3), "pending")],
    );
    let error = c.reject("DEAL_HISTORY", None);
    assert!(error.contains("condition violated for AMOUNT"), "{error}");
    assert_eq!(
        rows(&c.dwh, "SELECT revision FROM DEAL_HISTORY"),
        [vec![Integer(9)]]
    );
}

#[test]
fn a_nonzero_reader_rejects_zero_but_accepts_negative_values() {
    let c = setup(&STRICT.replace("tq.Number)", "tq.NonZeroNumber)"));
    publish(&c, "DEALS", 1, false, &[Live(1, 1, 1, 7, Some(-2), "paid")]);
    c.run("DEAL_HISTORY", &[]);
    c.run("DEALS", &[]);
    publish(&c, "DEALS", 2, false, &[Live(1, 2, 1, 7, Some(0), "paid")]);
    c.run("DEAL_HISTORY", &[]);
    let failure = c.reject("DEALS", None);
    assert!(
        failure.contains("NonZeroNumber") && failure.contains("AMOUNT"),
        "{failure}"
    );
    assert_eq!(
        rows(&c.dwh, "SELECT COUNT(*) FROM DEALS WHERE AMOUNT=-2"),
        [vec![Integer(1)]]
    );
}
