//! A new column may already have a value implied by a retained equation.
use super::fixture::{rows, Case};
use typeql_protocol::refresh::Action;

const MODEL: &str = r#"
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)
shop.Sale = tq.dimension()
local Sale = shop.Sale
Sale:declare("id", tq.Integer, {inverse=true})
Sale:declare("version", tq.Integer)
Sale:declare("ingested_at", tq.Time)
Sale:declare("memo", tq.Number | nil)
Sale:declare("discount", tq.Number, {when=Sale.version:gte(2)})
local sales = Sale:materialized_as{
    database="dwh", table="SALES", changes={input={database="raw",table="FEED"}}}
sales.ID = Sale.id
sales.VERSION = Sale.version
sales.INGESTED_AT = Sale.ingested_at
"#;

fn model(bindings: &str) -> String {
    format!("{MODEL}{bindings}\ndwh.SALES = sales\n")
}

fn initial(column: &str, binding: &str, value: i64) -> Case {
    let c = Case::new(&model(binding));
    c.enable_schemas();
    c.raw
        .execute_batch(
            "CREATE TABLE V1(_batch_id INTEGER,_seq INTEGER,_op TEXT,ID INTEGER,OBSERVED INTEGER)",
        )
        .unwrap();
    c.register_schema(
        "raw.FEED",
        1,
        "V1",
        &format!(r#"{{"ID":"ID","{column}":"OBSERVED","VERSION":1}}"#),
    );
    let raw = format!(
        r#"
        INSERT INTO V1 VALUES(1,1,'update',17,{value});
        INSERT INTO BATCHES VALUES('raw.FEED',1,'snapshot',0,1,60,1);
    "#
    );
    c.trace(&raw);
    c.raw.execute_batch(&raw).unwrap();
    c.run("SALES", &[]);
    c
}

#[test]
fn a_retained_equation_prevents_an_unverified_null_in_either_direction() {
    for (column, binding, value) in [
        ("PLUS", "sales.PLUS = Sale.memo + 1", 6),
        ("MEMO", "sales.MEMO = Sale.memo", 5),
    ] {
        let c = initial(column, binding, value);
        let before = rows(&c.dwh, "SELECT * FROM SALES");
        c.revise(&model("sales.PLUS = Sale.memo + 1\nsales.MEMO = Sale.memo"));
        let plan = c.preview("SALES");
        assert_eq!(
            plan.action,
            Action::MigrationRequired,
            "{:?}",
            plan.diagnostics
        );
        assert!(
            plan.migration
                .incompatible
                .iter()
                .any(|reason| reason.contains("PLUS") && reason.contains("MEMO")),
            "{:?}",
            plan.diagnostics
        );
        assert!(plan.jobs.is_empty());
        c.reject("SALES", None);
        assert_eq!(rows(&c.dwh, "SELECT * FROM SALES"), before);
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
        let before = rows(&c.dwh, "SELECT * FROM SALES");
        c.revise(&model(&format!("{binding}\nsales.MEMO = Sale.memo")));
        let plan = c.preview("SALES");
        assert_eq!(
            plan.action,
            Action::MigrationRequired,
            "{:?}",
            plan.diagnostics
        );
        assert!(
            plan.migration
                .incompatible
                .iter()
                .any(|reason| reason.contains("FLAG") && reason.contains("MEMO")),
            "{:?}",
            plan.diagnostics
        );
        assert!(plan.jobs.is_empty());
        c.reject("SALES", None);
        assert_eq!(rows(&c.dwh, "SELECT * FROM SALES"), before);
    }
}

#[test]
fn reading_the_old_version_in_a_new_predicate_does_not_constrain_the_new_value() {
    let c = initial("PLUS", "sales.PLUS = Sale.memo + 1", 6);
    c.revise(&model(
        "sales.PLUS = Sale.memo + 1\nsales.DISCOUNT = Sale.discount",
    ));
    let run = c.run("SALES", &[]);
    assert_eq!(run.plan.action, Action::Ingest);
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
fn input_membership_constrains_an_unstored_property_without_blocking_unrelated_additions() {
    let filtered = |bindings: &str| {
        model(bindings).replace(
            "local sales = Sale:materialized_as",
            "local Present = Sale:filter(Sale.memo:is_not(nil))\nlocal sales = Present:materialized_as",
        )
    };
    let c = Case::new(&filtered(""));
    c.enable_schemas();
    c.raw
        .execute_batch("CREATE TABLE V1(_batch_id INTEGER,_seq INTEGER,_op TEXT,ID INTEGER)")
        .unwrap();
    c.register_schema("raw.FEED", 1, "V1", r#"{"ID":"ID","VERSION":1}"#);
    c.raw
        .execute_batch(
            r#"
        INSERT INTO V1 VALUES(1,1,'update',17);
        INSERT INTO BATCHES VALUES('raw.FEED',1,'snapshot',0,1,60,1);
    "#,
        )
        .unwrap();
    c.run("SALES", &[]);
    let before = rows(&c.dwh, "SELECT * FROM SALES");
    // The column deliberately uses the wider nullable declaration on Sale.
    c.revise(&filtered("sales.MEMO = Sale.memo"));
    let plan = c.preview("SALES");
    assert_eq!(
        plan.action,
        Action::MigrationRequired,
        "{:?}",
        plan.diagnostics
    );
    assert!(
        plan.migration
            .incompatible
            .iter()
            .any(|reason| reason.contains("MEMO") && reason.contains("membership")),
        "{:?}",
        plan.diagnostics
    );
    assert!(plan.jobs.is_empty());
    c.reject("SALES", None);
    assert_eq!(rows(&c.dwh, "SELECT * FROM SALES"), before);

    c.revise(&filtered("sales.DISCOUNT = Sale.discount"));
    let run = c.run("SALES", &[]);
    assert_eq!(run.plan.action, Action::Ingest);
    assert_eq!(run.plan.migration.added, ["DISCOUNT"]);
    assert_eq!(
        rows(&c.dwh, "SELECT ID FROM SALES WHERE DISCOUNT IS NULL"),
        vec![vec![rusqlite::types::Value::Integer(17)]]
    );
}
