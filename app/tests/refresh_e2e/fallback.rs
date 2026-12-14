//! Both derived tables can enumerate Buyers. The text projection depends
//! on the totals, while rebuilding the totals also needs the raw amounts.
use super::fixture::{rows, Case};
use typeql_protocol::refresh::{Action, ReadStrategy, RefreshPlan};

const MODEL: &str = r#"
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)
shop.Event = tq.dimension()
local Event = shop.Event
Event:declare("id", tq.Integer, {inverse = true})
Event:declare("version", tq.Integer)
Event:declare("ingested_at", tq.Time)
Event:declare("g", tq.Integer)
Event:declare("amount", tq.Number)
local u = Event:materialized_as{
    database="dwh", table="U",
    changes={input={database="raw", table="U"}, mutable={AMOUNT=true}}}
u.ID = Event.id
u.VERSION = Event.version
u.INGESTED_AT = Event.ingested_at
u.G = Event.g
u.AMOUNT = Event.amount
dwh.U = u
local Buyers = Event.g:image{"buyer_id"}
Buyers.total = Event.amount:sum{by=Event.g}
shop.Buyers = Buyers
local totals = Buyers:materialized_as{
    database="dwh", table="BUYER_TOTALS", refresh={mode="incremental"}}
totals.ID = Buyers.buyer_id
totals.TOTAL = Buyers.total
dwh.BUYER_TOTALS = totals
local t = Buyers:materialized_as{
    database="dwh", table="T", refresh={mode="incremental"}}
t.ID = Buyers.buyer_id
t.TXT = Buyers.total:to_string()
dwh.T = t
"#;

#[test]
fn cyclic_or_inconsistent_intermediate_requires_a_new_base_cut() {
    let c = Case::new(MODEL);
    c.raw
        .execute_batch(
            "CREATE TABLE U(
                 _batch_id INTEGER, _seq INTEGER, _op TEXT,
                 ID INTEGER, G INTEGER, AMOUNT REAL, VERSION INTEGER);
             INSERT INTO U VALUES(1,1,'update',1,77,1,1);",
        )
        .unwrap();
    c.publish("U", 1, "snapshot", false);
    c.run("U", &[]);
    let initial = c.run("BUYER_TOTALS", &[]);
    assert_eq!(initial.plan.read_strategy, ReadStrategy::BaseOnly);
    let text = c.run("T", &[]);
    assert_eq!(text.position("BUYER_TOTALS"), 1);
    // Verify owns the current head while the writing run still attests T@1.
    let verify = c.run("T", &[]);
    assert_eq!(verify.plan.action, Action::Verify);
    assert_ne!(verify.plan.plan_id, text.plan.plan_id);
    assert_eq!(verify.receipt.publication, text.receipt.publication);
    c.raw
        .execute_batch("INSERT INTO U VALUES(2,1,'update',1,77,0.5,1),(2,2,'update',2,77,2.5,1);")
        .unwrap();
    c.publish("U", 2, "delta", false);
    let update = c.run("U", &[]);
    let before = rows(&c.dwh, "SELECT * FROM BUYER_TOTALS");
    // Reject damaged proof before classifying a cycle or an inconsistent
    // cut. This includes the consumed version of U, even though its head
    // has advanced and the independent proposal could read U@2 directly.
    for (target, mutation) in [
        ("dwh.T", "json_set(receipt,'$.read_equations',json('[]'))"),
        ("dwh.T", "json_set(receipt,'$.positions',json('[]'))"),
        ("dwh.T", "json_set(receipt,'$.plan_id','wrong')"),
        ("dwh.T", "(SELECT r.receipt FROM _tq_runs r JOIN _tq_heads h USING(plan_id) WHERE h.target='dwh.T')"),
        ("dwh.U", "json_set(receipt,'$.positions',json('[]'))"),
    ] {
        let original: String = c.dwh.query_row(
            "SELECT receipt FROM _tq_publications WHERE target=? AND version=1",
            [target], |row| row.get(0)
        ).unwrap();
        c.dwh.execute(&format!("UPDATE _tq_publications SET receipt={mutation} WHERE target=? AND version=1"), [target]).unwrap();
        let refused = c.invoke("BUYER_TOTALS", &["--full", "--plan"], None);
        assert!(!refused.status.success(), "{target} {mutation}: {refused:?}");
        c.dwh.execute("UPDATE _tq_publications SET receipt=? WHERE target=? AND version=1", [original.as_str(), target]).unwrap();
    }
    let preview = c.invoke("BUYER_TOTALS", &["--full", "--plan"], None);
    assert!(preview.status.success(), "{preview:?}");
    let json: serde_json::Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert!(json["receipt"].is_null());
    let plan: RefreshPlan = serde_json::from_value(json["plan"].clone()).unwrap();
    assert_eq!(plan.action, Action::Full);
    assert_eq!(plan.read_strategy, ReadStrategy::BaseOnly);
    let pins = plan.request.discovery.unwrap().intervals;
    assert_eq!(pins.len(), 1);
    assert_eq!(pins[0].to, update.receipt.publication);
    assert_eq!(rows(&c.dwh, "SELECT * FROM BUYER_TOTALS"), before);

    let applied = c.run("BUYER_TOTALS", &["--full"]);
    assert_eq!(applied.plan.read_strategy, ReadStrategy::BaseOnly);
    assert_eq!(applied.receipt.positions, [update.receipt.publication]);
    c.compare(
        "BUYER_TOTALS",
        "ID,TOTAL",
        1,
        "SELECT G,SUM(AMOUNT) FROM U WHERE _batch_id=2 GROUP BY G",
    );

    // Missing historical evidence is corruption, even when it mentions
    // upstream unavailability and a valid base-only plan exists.
    c.dwh
        .execute("DELETE FROM _tq_publications WHERE target='dwh.T'", [])
        .unwrap();
    let refused = c.invoke("BUYER_TOTALS", &["--full", "--plan"], None);
    assert!(!refused.status.success(), "{refused:?}");
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("missing applied publication"),
        "{refused:?}"
    );
}

#[test]
fn older_valid_receipt_cannot_replace_the_run_selected_by_the_head() {
    let c = super::initial();
    let before = rows(&c.dwh, "SELECT * FROM BUYER_TOTALS ORDER BY BUYER_ID");
    let update = c.ingest(2, "delta", false, &[super::Deal(22, 11, Some(25), "paid")]);
    assert_eq!(
        update.receipt.counters.rows_before,
        update.receipt.counters.rows_after
    );
    assert_eq!(
        c.dwh
            .execute(
                "UPDATE _tq_runs SET receipt=(
           SELECT receipt FROM _tq_publications WHERE target='dwh.DEALS' AND version=1
         ) WHERE plan_id=?",
                [&update.plan.plan_id],
            )
            .unwrap(),
        1
    );
    // Validate the selected run both as a value input and as a predecessor.
    for table in ["BUYER_TOTALS", "DEALS"] {
        let error = c.reject(table, None);
        assert!(
            error.contains("invalid saved run or receipt"),
            "{table}: {error}"
        );
    }
    assert_eq!(
        rows(&c.dwh, "SELECT * FROM BUYER_TOTALS ORDER BY BUYER_ID"),
        before
    );
}
