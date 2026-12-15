//! Change the saved model between CLI runs. The oracle uses supplier values
//! and publication times, including facts absent at the migration boundary.
use super::fixture::{rows, Case, Run};
use rusqlite::types::Value;
use std::collections::BTreeMap;
use typeql_protocol::refresh::Action;

#[path = "revisioned/reset.rs"]
mod reset;

const SOURCE: &str = r#"
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)

shop.Sale = tq.dimension()
local Sale = shop.Sale
Sale:declare("id", tq.Integer, {inverse=true})
Sale:declare("version", tq.Integer)
Sale:declare("ingested_at", tq.Time)
Sale:declare("amount", tq.Integer)

local sales = Sale:materialized_as{
    database="dwh", table="SALES",
    changes={input={database="raw", table="FEED"}, allow_delete=true, mutable={AMOUNT=true}}}
sales.ID = Sale.id
sales.VERSION = Sale.version
sales.INGESTED_AT = Sale.ingested_at
sales.AMOUNT = Sale.amount
dwh.SALES = sales
"#;

const AMOUNTS: &str = r#"
local Positive = Sale:filter(Sale.id:gt(0))
local amounts = Positive:materialized_as{
    database="dwh", table="AMOUNTS", refresh={mode="incremental"}}
amounts.ID = Positive.id
amounts.AMOUNT = Positive.amount
dwh.AMOUNTS = amounts
"#;

fn discount_model(declaration: &str) -> String {
    SOURCE
        .replace(
            "local sales =",
            &format!("Sale:declare(\"discount\", {declaration})\nlocal sales ="),
        )
        .replace("AMOUNT=true", "AMOUNT=true, DISCOUNT=true")
        .replace("dwh.SALES =", "sales.DISCOUNT = Sale.discount\ndwh.SALES =")
        + AMOUNTS
}

fn raw(c: &Case, sql: &str) {
    c.trace(sql);
    c.raw.execute_batch(sql).unwrap();
}

// Cover schema, data, changes, history (including deleted keys), positions,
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

fn reject_atomically(c: &Case, flags: &[&str], fault: Option<&str>, reason: &str) {
    let before = managed(c);
    let output = c.invoke("SALES", flags, fault);
    assert!(!output.status.success(), "{output:?}");
    let message = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(message.to_lowercase().contains(reason), "{message}");
    assert_eq!(managed(c), before);
}

fn check_amounts(c: &Case, sales: &Run, written: u64, oracle: &str) {
    let run = c.run("AMOUNTS", &[]);
    assert!(matches!(
        run.plan.action,
        Action::Verify | Action::Incremental
    ));
    assert!(run.plan.migration.backfill.is_empty());
    assert!(!run.plan.migration.membership);
    assert!(run.receipt.positions.contains(&sales.receipt.publication));
    assert_eq!(run.receipt.counters.written, written);
    assert_eq!(run.receipt.counters.deleted, 0);
    c.compare("AMOUNTS", "ID,AMOUNT", 1, oracle);
}

fn original_format() -> (Case, Run) {
    original_format_for(SOURCE)
}

fn original_format_for(source: &str) -> (Case, Run) {
    let c = Case::new(&format!("{source}{AMOUNTS}"));
    c.enable_schemas();
    raw(
        &c,
        "CREATE TABLE V1(_batch_id INTEGER,_seq INTEGER,_op TEXT,ID INTEGER,PRICE INTEGER)",
    );
    c.register_schema(
        "raw.FEED",
        1,
        "V1",
        r#"{"ID":"ID","AMOUNT":"PRICE","VERSION":1}"#,
    );
    raw(
        &c,
        r#"
        INSERT INTO V1 VALUES(1,1,'update',17,100),(1,2,'update',18,80);
        INSERT INTO BATCHES VALUES('raw.FEED',1,'snapshot',0,2,60,1);
    "#,
    );
    let initial = c.run("SALES", &[]);
    c.run("AMOUNTS", &[]);
    (c, initial)
}

#[test]
fn a_reader_can_switch_to_a_new_copy_of_the_physical_fact_key() {
    let source = SOURCE.replace("changes=", "key={\"ID\"}, changes=");
    let (c, initial) = original_format_for(&source);
    // AAA sorts before ID in recovery. A reader using it now needs both
    // the old journal value for 17 and the untouched row for 18.
    let revised = source.replace("dwh.SALES =", "sales.AAA = Sale.id\ndwh.SALES =");
    c.revise(&format!("{revised}{AMOUNTS}"));
    raw(
        &c,
        "CREATE TABLE V2(_batch_id INTEGER,_seq INTEGER,_op TEXT,ID INTEGER,
                         AAA INTEGER,PRICE INTEGER)",
    );
    c.register_schema(
        "raw.FEED",
        2,
        "V2",
        r#"{"ID":"ID","AAA":"AAA","AMOUNT":"PRICE","VERSION":1}"#,
    );
    raw(
        &c,
        r#"
        INSERT INTO V2 VALUES(2,1,'update',17,17,110),(2,2,'update',19,19,30);
        INSERT INTO BATCHES VALUES('raw.FEED',2,'delta',0,2,120,2);
    "#,
    );
    let extended = c.run("SALES", &[]);
    assert_eq!(
        extended.receipt.predecessor,
        Some(initial.receipt.publication)
    );
    assert_eq!(extended.plan.migration.copies["AAA"], "ID");
    c.compare(
        "SALES",
        "ID,AAA,unixepoch(INGESTED_AT),AMOUNT",
        1,
        "SELECT * FROM (VALUES (17,17,60,110),(18,18,60,80),(19,19,120,30))",
    );
    check_amounts(
        &c,
        &extended,
        2,
        "SELECT * FROM (VALUES (17,110),(18,80),(19,30))",
    );
    let repeat = c.run("AMOUNTS", &[]);
    assert_eq!(repeat.plan.action, Action::Verify);
    assert!(repeat
        .plan
        .read_equations
        .iter()
        .any(|e| e.used && e.columns == ["AAA"]));
}

fn publish_new_format(c: &Case) {
    raw(
        c,
        "CREATE TABLE V2(_batch_id INTEGER,_seq INTEGER,_op TEXT,ID INTEGER,
                         VERSION INTEGER,AMOUNT INTEGER,DISCOUNT INTEGER)",
    );
    c.register_schema(
        "raw.FEED",
        2,
        "V2",
        r#"{"ID":"ID","AMOUNT":"AMOUNT","VERSION":"VERSION","DISCOUNT":"DISCOUNT"}"#,
    );
    raw(
        c,
        r#"
        INSERT INTO V2 VALUES(2,1,'update',17,1,110,0),(2,2,'update',19,2,30,5);
        INSERT INTO BATCHES VALUES('raw.FEED',2,'delta',0,2,120,2);
    "#,
    );
}

fn accept_new_format(c: &Case, previous: &Run) -> Run {
    let delta = c.run("SALES", &[]);
    assert_eq!(
        delta.receipt.predecessor.as_ref(),
        Some(&previous.receipt.publication)
    );
    assert_eq!(delta.position("FEED"), 2);
    assert_eq!(
        delta.receipt.publication.generation,
        previous.receipt.publication.generation
    );
    c.compare(
        "SALES",
        "ID,VERSION,unixepoch(INGESTED_AT),AMOUNT,DISCOUNT",
        1,
        "SELECT * FROM (VALUES (17,1,60,110,0),(18,1,60,80,NULL),(19,2,120,30,5))",
    );
    check_amounts(
        c,
        &delta,
        2,
        "SELECT * FROM (VALUES (17,110),(18,80),(19,30))",
    );
    assert_eq!(c.run("SALES", &[]).plan.action, Action::Verify);
    delta
}

#[test]
fn nullable_addition_keeps_the_old_format_and_continues_with_a_delta() {
    let (c, initial) = original_format();
    let amounts = rows(&c.dwh, "SELECT * FROM AMOUNTS ORDER BY ID");

    c.revise(&discount_model("tq.Integer | nil"));
    reject_atomically(&c, &[], Some("before_commit"), "interrupted before_commit");
    let extended = c.run("SALES", &[]);
    assert_eq!(extended.position("FEED"), 1);
    assert_eq!(
        extended.receipt.publication.generation,
        initial.receipt.publication.generation
    );
    assert_eq!(extended.plan.migration.added, ["DISCOUNT"]);
    c.compare(
        "SALES",
        "ID,VERSION,unixepoch(INGESTED_AT),AMOUNT,DISCOUNT",
        1,
        "SELECT * FROM (VALUES (17,1,60,100,NULL),(18,1,60,80,NULL))",
    );
    check_amounts(&c, &extended, 0, "SELECT ID,PRICE FROM V1");
    assert_eq!(rows(&c.dwh, "SELECT * FROM AMOUNTS ORDER BY ID"), amounts);

    publish_new_format(&c);
    accept_new_format(&c, &extended);
}

#[test]
fn pending_delta_can_install_a_nullable_field_with_an_explicit_mapping() {
    let (c, initial) = original_format();
    publish_new_format(&c);
    c.revise(&discount_model("tq.Integer | nil"));

    // One publication extends the layout and applies batch 2. ID 18 is
    // absent from the delta and must keep both its value and first arrival.
    reject_atomically(&c, &[], Some("before_commit"), "interrupted before_commit");
    let delta = accept_new_format(&c, &initial);
    assert_eq!(delta.plan.migration.added, ["DISCOUNT"]);
}

#[test]
fn historical_null_does_not_authorize_an_unmapped_pending_delta() {
    let (c, initial) = original_format();
    raw(
        &c,
        "
        INSERT INTO V1 VALUES(2,1,'update',17,110);
        INSERT INTO BATCHES VALUES('raw.FEED',2,'delta',0,1,120,1);
    ",
    );
    c.revise(&discount_model("tq.Integer | nil"));
    reject_atomically(&c, &[], None, "explicit format mapping for column discount");

    // The same pending batch is still valid under the original definition.
    c.revise(&format!("{SOURCE}{AMOUNTS}"));
    let old = c.run("SALES", &[]);
    assert_eq!(
        old.receipt.predecessor.as_ref(),
        Some(&initial.receipt.publication)
    );
    assert_eq!(old.position("FEED"), 2);
    c.compare(
        "SALES",
        "ID,VERSION,unixepoch(INGESTED_AT),AMOUNT",
        1,
        "SELECT * FROM (VALUES (17,1,60,110),(18,1,60,80))",
    );
}

#[test]
fn revised_when_requires_a_corrected_snapshot_on_both_entry_and_exit() {
    let model = discount_model("tq.Integer, {when=Sale.version:gte(3)}")
        + r#"
local Discounted = Sale:filter(Sale.discount:gte(0))
local discounts = Discounted:materialized_as{
    database="dwh", table="DISCOUNTS", refresh={mode="incremental"}}
discounts.ID = Discounted.id
discounts.DISCOUNT = Discounted.discount
dwh.DISCOUNTS = discounts
"#;
    let c = Case::new(&model);
    raw(
        &c,
        "
        CREATE TABLE FEED(_batch_id INTEGER,_seq INTEGER,_op TEXT,ID INTEGER,
                          VERSION INTEGER,AMOUNT INTEGER,DISCOUNT INTEGER);
        INSERT INTO FEED VALUES(1,1,'update',17,1,100,NULL),
                               (1,2,'update',18,2,80,NULL),
                               (1,3,'update',19,3,50,5);
        INSERT INTO BATCHES VALUES('raw.FEED',1,'snapshot',0,3,60);
    ",
    );
    let initial = c.run("SALES", &[]);
    c.run("AMOUNTS", &[]);
    c.run("DISCOUNTS", &[]);
    c.compare("DISCOUNTS", "ID,DISCOUNT", 1, "SELECT 19,5");

    // Version 2 must first acquire a discount, then lose it. A zero is
    // present, so the second revision must reject it before any masking.
    for (batch, threshold, discount) in [(2, 2, "0"), (3, 3, "NULL")] {
        c.revise(&model.replace("version:gte(3)", &format!("version:gte({threshold})")));
        reject_atomically(&c, &[], None, "discount");
        raw(
            &c,
            &format!(
                "
            INSERT INTO FEED VALUES({batch},1,'update',17,1,100,NULL),
                                   ({batch},2,'update',18,2,80,{discount}),
                                   ({batch},3,'update',19,3,50,5);
            INSERT INTO BATCHES VALUES('raw.FEED',{batch},'snapshot',0,3,{batch}*60);
        "
            ),
        );
        reject_atomically(&c, &[], Some("before_commit"), "interrupted before_commit");
        let applied = c.run("SALES", &[]);
        assert_eq!(applied.position("FEED"), batch);
        assert_eq!(
            applied.receipt.publication.generation,
            initial.receipt.publication.generation
        );
        assert_eq!(applied.receipt.counters.updated, 1);
        c.compare(
            "SALES",
            "ID,VERSION,unixepoch(INGESTED_AT),AMOUNT,DISCOUNT",
            1,
            &format!("SELECT ID,VERSION,60,AMOUNT,DISCOUNT FROM FEED WHERE _batch_id={batch}"),
        );
        check_amounts(
            &c,
            &applied,
            0,
            "SELECT ID,AMOUNT FROM FEED WHERE _batch_id=1",
        );
        let report = c.run("DISCOUNTS", &[]);
        assert!(report
            .receipt
            .positions
            .contains(&applied.receipt.publication));
        c.compare(
            "DISCOUNTS",
            "ID,DISCOUNT",
            1,
            &format!(
                "SELECT ID,DISCOUNT FROM FEED WHERE _batch_id={batch} AND VERSION>={threshold}"
            ),
        );
    }

    // With no version 4 yet, narrowing to exactly 3 needs no corrections.
    // The next delta is legal only under the newly installed definition.
    c.revise(&model.replace("version:gte(3)", "version:eq(3)"));
    let switched = c.run("SALES", &[]);
    assert_eq!(switched.position("FEED"), 3);
    check_amounts(
        &c,
        &switched,
        0,
        "SELECT ID,AMOUNT FROM FEED WHERE _batch_id=1",
    );
    raw(
        &c,
        "
        INSERT INTO FEED VALUES(4,1,'update',20,4,30,NULL);
        INSERT INTO BATCHES VALUES('raw.FEED',4,'delta',0,1,240);
    ",
    );
    let delta = c.run("SALES", &[]);
    assert_eq!(delta.position("FEED"), 4);
    c.compare(
        "SALES",
        "ID,VERSION,unixepoch(INGESTED_AT),AMOUNT,DISCOUNT",
        1,
        "SELECT ID,VERSION,60,AMOUNT,DISCOUNT FROM FEED WHERE _batch_id=3
         UNION ALL SELECT 20,4,240,30,NULL",
    );
    c.run("DISCOUNTS", &[]);
    c.compare("DISCOUNTS", "ID,DISCOUNT", 1, "SELECT 19,5");
}

fn original_sales(model: &str) -> Case {
    let c = Case::new(model);
    raw(
        &c,
        "
        CREATE TABLE FEED(_batch_id INTEGER,_seq INTEGER,_op TEXT,ID INTEGER,
                          VERSION INTEGER,AMOUNT INTEGER);
        INSERT INTO FEED VALUES(1,1,'update',17,1,100),(1,2,'update',18,3,80);
        INSERT INTO BATCHES VALUES('raw.FEED',1,'snapshot',0,2,'2026-01-02T09:00:00.123456789Z');
    ",
    );
    c
}

fn permanent_sales() -> (Case, String) {
    // Deletion and recreation must not be a valid path between snapshots.
    let model = SOURCE.replace("allow_delete=true", "allow_delete=false");
    let c = original_sales(&model);
    let initial = c.run("SALES", &[]);
    assert_eq!(initial.position("FEED"), 1);
    c.compare(
        "SALES",
        "ID,VERSION,AMOUNT",
        1,
        "SELECT ID,VERSION,AMOUNT FROM FEED",
    );
    (c, model.replace("FEED", "REPLACEMENT"))
}

fn replacement_snapshot(version: i64, breaking: bool, key: &str, revision: &str) -> Case {
    let (c, model) = permanent_sales();
    let flag = u8::from(breaking);
    raw(
        &c,
        &format!(
            "
        CREATE TABLE REPLACEMENT(_batch_id INTEGER,_seq INTEGER,_op TEXT,{key} INTEGER,
                                 {revision} INTEGER,AMOUNT INTEGER);
        INSERT INTO REPLACEMENT VALUES(1,1,'update',18,{version},90),
                                      (1,2,'update',19,2,70),
                                      (1,3,'update',17,1,100);
        INSERT INTO BATCHES VALUES('raw.REPLACEMENT',1,'snapshot',{flag},3,'2026-01-02T11:00:00Z');
    "
        ),
    );
    c.revise(
        &model
            .replace("sales.ID =", &format!("sales.{key} ="))
            .replace("sales.VERSION =", &format!("sales.{revision} =")),
    );
    c
}

#[test]
fn reset_checks_immutable_versions_even_when_physical_columns_are_renamed() {
    for (key, revision) in [("ID", "VERSION"), ("REF_ID", "REVISION")] {
        let rejected = replacement_snapshot(1, false, key, revision);
        reject_atomically(
            &rejected,
            &["--reset"],
            None,
            &format!("immutable {}", revision.to_lowercase()),
        );

        // Use a separate registry. A published snapshot cannot be edited in place.
        let corrected = replacement_snapshot(1, true, key, revision);
        let reset = corrected.run("SALES", &["--reset"]);
        assert_eq!(reset.plan.action, Action::Reset);
        assert!(reset.receipt.breaking);
        assert_eq!(reset.position("REPLACEMENT"), 1);
        corrected.compare(
            "SALES",
            &format!("{key},{revision},INGESTED_AT,AMOUNT"),
            1,
            "SELECT * FROM (VALUES (17,1,'2026-01-02T09:00:00.123456789Z',100),
                                   (18,1,'2026-01-02T09:00:00.123456789Z',90),
                                   (19,2,'2026-01-02T11:00:00.000000000Z',70))",
        );
    }
}

#[test]
fn breaking_reset_still_requires_a_positive_version() {
    let c = replacement_snapshot(0, true, "ID", "VERSION");
    reject_atomically(&c, &["--reset"], None, "invalid version");
}

#[test]
fn reset_detects_a_forbidden_delete_of_a_live_fact_missing_from_the_snapshot() {
    let (c, model) = permanent_sales();
    // Retain 18 unchanged and omit 17. There is no explicit delete operation.
    raw(
        &c,
        "
        CREATE TABLE REPLACEMENT AS SELECT * FROM FEED WHERE 0;
        INSERT INTO REPLACEMENT VALUES(1,1,'update',18,3,80);
        INSERT INTO BATCHES VALUES('raw.REPLACEMENT',1,'snapshot',0,1,'2026-01-02T11:00:00Z');
    ",
    );
    c.revise(&model);
    reject_atomically(&c, &["--reset"], None, "delete forbidden");
}

fn replacement() -> Case {
    let c = original_sales(SOURCE);
    raw(
        &c,
        "
        INSERT INTO FEED VALUES(2,1,'delete',17,NULL,NULL);
        INSERT INTO BATCHES VALUES('raw.FEED',2,'delta',0,1,'2026-01-02T10:00:00Z');
    ",
    );
    let previous = c.run("SALES", &[]);
    assert_eq!(previous.position("FEED"), 2);
    c.compare(
        "SALES",
        "ID,VERSION,INGESTED_AT,AMOUNT",
        1,
        "SELECT 18,3,'2026-01-02T09:00:00.123456789Z',80",
    );
    // The common fact changes only its mutable amount.
    raw(
        &c,
        "
        CREATE TABLE REPLACEMENT AS SELECT * FROM FEED WHERE 0;
        INSERT INTO REPLACEMENT VALUES(1,1,'update',18,3,90),(1,2,'update',19,2,70);
        INSERT INTO BATCHES VALUES('raw.REPLACEMENT',1,'snapshot',0,2,'2026-01-02T11:00:00Z');
    ",
    );
    c.revise(&SOURCE.replace("FEED", "REPLACEMENT"));
    c
}

#[test]
fn reset_preserves_first_arrival_for_live_and_absent_facts() {
    let c = replacement();
    reject_atomically(
        &c,
        &["--reset"],
        Some("before_commit"),
        "interrupted before_commit",
    );
    let reset = c.run("SALES", &["--reset"]);
    assert_eq!(reset.plan.action, Action::Reset);
    assert_eq!(reset.position("REPLACEMENT"), 1);
    c.compare(
        "SALES",
        "ID,VERSION,INGESTED_AT,AMOUNT",
        1,
        "SELECT * FROM (VALUES (18,3,'2026-01-02T09:00:00.123456789Z',90),
                               (19,2,'2026-01-02T11:00:00.000000000Z',70))",
    );

    // 17 was absent both at the old cut and from the replacement snapshot.
    raw(
        &c,
        "
        INSERT INTO REPLACEMENT VALUES(2,1,'update',17,1,110);
        INSERT INTO BATCHES VALUES('raw.REPLACEMENT',2,'delta',0,1,'2026-01-02T12:00:00Z');
    ",
    );
    let returned = c.run("SALES", &[]);
    assert_eq!(returned.position("REPLACEMENT"), 2);
    c.compare(
        "SALES",
        "ID,VERSION,INGESTED_AT,AMOUNT",
        1,
        "SELECT * FROM (VALUES (17,1,'2026-01-02T09:00:00.123456789Z',110),
                               (18,3,'2026-01-02T09:00:00.123456789Z',90),
                               (19,2,'2026-01-02T11:00:00.000000000Z',70))",
    );
}

#[test]
fn missing_history_of_a_deleted_fact_blocks_identity_preserving_reset() {
    let c = replacement();
    let history: String = c
        .dwh
        .query_row(
            "SELECT name FROM sqlite_schema WHERE type='table' AND name GLOB '_tq_first_seen_*'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let deleted = c
        .dwh
        .execute(&format!("DELETE FROM \"{history}\" WHERE k0=17"), [])
        .unwrap();
    assert_eq!(deleted, 1);
    reject_atomically(&c, &["--reset"], None, "history");
}

#[test]
fn changing_the_id_metric_requires_an_explicit_new_history() {
    let c = replacement();
    // ID remains INTEGER and value 18 recurs. Neither proves correspondence.
    let rekeyed = SOURCE
        .replace("\"id\"", "\"external_id\"")
        .replace("Sale.id", "Sale.external_id");
    c.revise(&rekeyed);
    assert_eq!(c.preview("SALES").action, Action::MigrationRequired);
    reject_atomically(&c, &[], None, "key");
    c.revise(&rekeyed.replace("FEED", "REPLACEMENT"));
    reject_atomically(&c, &[], None, "reset");
    let run = c.run("SALES", &["--reset"]);
    assert_eq!(run.plan.action, Action::Reset);
    c.compare(
        "SALES",
        "ID,VERSION,INGESTED_AT,AMOUNT",
        1,
        "SELECT ID,VERSION,'2026-01-02T11:00:00.000000000Z',AMOUNT FROM REPLACEMENT",
    );
}

#[test]
fn composite_keys_and_independent_roots_have_separate_histories() {
    let c = Case::new(
        r#"
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)

local function source(name)
    shop[name] = tq.dimension()
    local D = shop[name]
    D:declare("id", tq.product{tenant=tq.String, number=tq.Integer}, {inverse=true})
    D:declare("version", tq.Integer)
    D:declare("ingested_at", tq.Time)
    local t = D:materialized_as{
        database="dwh", table=name,
        changes={input={database="raw", table=name}, allow_delete=true}}
    t.TENANT = D.id.tenant
    t.ID = D.id.number
    t.VERSION = D.version
    t.INGESTED_AT = D.ingested_at
    dwh[name] = t
end

source("ORDERS")
source("RETURNS")
"#,
    );
    raw(&c, "
        CREATE TABLE ORDERS(_batch_id INTEGER,_seq INTEGER,_op TEXT,TENANT TEXT,ID INTEGER,VERSION INTEGER);
        CREATE TABLE RETURNS AS SELECT * FROM ORDERS WHERE 0;
        INSERT INTO ORDERS VALUES(1,1,'update','a',17,1),(2,1,'update','b',17,1),
                                 (2,2,'delete','a',17,NULL),(3,1,'update','a',17,1),
                                 (3,2,'update','a',18,1);
        INSERT INTO RETURNS VALUES(1,1,'update','a',17,1);
        INSERT INTO BATCHES VALUES('raw.ORDERS',1,'snapshot',0,1,60),
                                  ('raw.ORDERS',2,'delta',0,2,120),
                                  ('raw.ORDERS',3,'delta',0,2,180),
                                  ('raw.RETURNS',1,'snapshot',0,1,240);
    ");
    assert_eq!(c.run("ORDERS", &[]).position("ORDERS"), 3);
    c.run("RETURNS", &[]);
    c.compare(
        "ORDERS",
        "TENANT,ID,unixepoch(INGESTED_AT)",
        2,
        "SELECT * FROM (VALUES ('a',17,60),('a',18,180),('b',17,120))",
    );
    c.compare(
        "RETURNS",
        "TENANT,ID,unixepoch(INGESTED_AT)",
        2,
        "SELECT 'a',17,240",
    );
}

const CODED_SALES: &str = r#"
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)

shop.Deal = tq.dimension()
local Deal = shop.Deal
Deal:declare("id", tq.Integer, {inverse=true})
Deal:declare("code", tq.Integer)
Deal:declare("version", tq.Integer)
Deal:declare("ingested_at", tq.Time)
local t = Deal:materialized_as{
    database="dwh", table="SALES", key={"CODE"},
    changes={input={database="raw", table="FEED"}, allow_delete=true}}
t.CODE = Deal.code
t.ID = Deal.id
t.VERSION = Deal.version
t.INGESTED_AT = Deal.ingested_at
dwh.SALES = t
"#;

fn coded_sales() -> Case {
    let c = Case::new(CODED_SALES);
    raw(&c, "
        CREATE TABLE FEED(_batch_id INTEGER,_seq INTEGER,_op TEXT,CODE INTEGER,ID INTEGER,VERSION INTEGER);
        INSERT INTO FEED VALUES(1,1,'update',1,17,1),(1,2,'update',3,19,1);
        INSERT INTO BATCHES VALUES('raw.FEED',1,'snapshot',0,2,60);
    ");
    let initial = c.run("SALES", &[]);
    assert_eq!(initial.receipt.definition.key, ["CODE"]);
    c.compare(
        "SALES",
        "ID,CODE,unixepoch(INGESTED_AT)",
        1,
        "SELECT * FROM (VALUES (17,1,60),(19,3,60))",
    );

    c
}

#[test]
fn reset_preserves_immutable_properties_across_a_rename_and_type_change() {
    let original = CODED_SALES
        .replace("key={\"CODE\"}", "key={\"ID\"}")
        .replace("allow_delete=true", "allow_delete=false");
    for (ty, carrier, code, breaking, error) in [
        ("tq.Integer | nil", "INTEGER", 1, 0, None),
        (
            "tq.Integer | nil",
            "INTEGER",
            2,
            0,
            Some("immutable external_code"),
        ),
        ("tq.Integer | nil", "INTEGER", 2, 1, None),
        (
            "tq.String | nil",
            "TEXT",
            1,
            0,
            Some("cannot verify transitions for external_code"),
        ),
    ] {
        let c = Case::new(&original);
        raw(&c, &format!("
            CREATE TABLE FEED(_batch_id INTEGER,_seq INTEGER,_op TEXT,ID INTEGER,VERSION INTEGER,CODE INTEGER);
            INSERT INTO FEED VALUES(1,1,'update',17,1,1);
            INSERT INTO BATCHES VALUES('raw.FEED',1,'snapshot',0,1,60);
            CREATE TABLE REPLACEMENT(_batch_id INTEGER,_seq INTEGER,_op TEXT,ID INTEGER,VERSION INTEGER,EXTERNAL_CODE {carrier});
            INSERT INTO REPLACEMENT VALUES(1,1,'update',17,1,{code});
            INSERT INTO BATCHES VALUES('raw.REPLACEMENT',1,'snapshot',{breaking},1,180);
        "));
        let before = c.run("SALES", &[]);
        let revised = original
            .replace("\"code\", tq.Integer", &format!("\"code\", {ty}"))
            .replace("t.CODE =", "t.EXTERNAL_CODE =");
        c.revise(&revised.replace("FEED", "REPLACEMENT"));
        if let Some(reason) = error {
            reject_atomically(&c, &["--reset"], None, reason);
            continue;
        }
        let reset = c.run("SALES", &["--reset"]);
        let old = before.receipt.definition.fact.as_ref().unwrap();
        let new = reset.receipt.definition.fact.as_ref().unwrap();
        assert_eq!(old.declarations["CODE"], new.declarations["EXTERNAL_CODE"]);
        assert_ne!(old.properties["CODE"], new.properties["EXTERNAL_CODE"]);
        let current = &reset.receipt.definition;
        let renamed = current
            .slots
            .iter()
            .find(|s| s.name == "EXTERNAL_CODE")
            .unwrap();
        assert!(!matches!(
            current.copy_source(&before.receipt.definition, renamed),
            Ok(Some(_))
        ));
        c.compare(
            "SALES",
            "ID,EXTERNAL_CODE,unixepoch(INGESTED_AT)",
            1,
            &format!("SELECT 17,{code},60"),
        );
    }
}

#[test]
fn breaking_cannot_temporarily_reassign_either_fact_key_within_one_generation() {
    for (code, id) in [(1, 18), (2, 17)] {
        let c = coded_sales();
        // The last update restores the initial row. Checking only the
        // normalized delta would miss both kinds of identity change.
        raw(
            &c,
            &format!(
                "
            INSERT INTO FEED VALUES(2,1,'delete',1,NULL,NULL),
                                   (2,2,'update',{code},{id},1),
                                   (2,3,'delete',{code},NULL,NULL),
                                   (2,4,'update',1,17,1);
            INSERT INTO BATCHES VALUES('raw.FEED',2,'delta',1,4,120);
        "
            ),
        );
        reject_atomically(&c, &[], None, "physical and logical fact keys");
    }
}

#[test]
fn filtered_fact_key_must_match_its_declaration_on_each_raw_update() {
    let c = Case::new(
        &CODED_SALES
            .replace(
                "local t = Deal:materialized_as",
                "local F = Deal:filter(Deal.version:gte(1))\nlocal t = F:materialized_as",
            )
            .replace("key={\"CODE\"}", "key={\"ID\"}")
            .replace("t.CODE = Deal.code", "t.A = F.id"),
    );
    raw(&c, "
        CREATE TABLE FEED(_batch_id INTEGER,_seq INTEGER,_op TEXT,ID INTEGER,A INTEGER,VERSION INTEGER);
        INSERT INTO FEED VALUES(1,1,'update',17,17,1);
        INSERT INTO BATCHES VALUES('raw.FEED',1,'snapshot',0,1,60);
    ");
    let initial = c.run("SALES", &[]);
    let d = &initial.receipt.definition;
    assert_eq!(d.key, ["ID"]);
    assert_eq!(d.fact.as_ref().unwrap().key, ["A"]);
    // The second update hides the wrong ID at the endpoint. Breaking
    // permits transition changes but cannot make the two IDs disagree.
    raw(
        &c,
        "
        INSERT INTO FEED VALUES(2,1,'update',17,18,1),(2,2,'update',17,17,1);
        INSERT INTO BATCHES VALUES('raw.FEED',2,'delta',1,2,120);
    ",
    );
    reject_atomically(&c, &[], None, "inconsistent bindings");
}

#[test]
fn filtered_changes_reject_hidden_out_of_population_updates_even_when_breaking() {
    for (predicate, owner, bad, reason) in [
        ("Sale.version:eq(2)", "F", "1,NULL", "version=1"),
        (
            "Sale.version:gte(2)",
            "Sale",
            "1,NULL",
            "outside declared filter",
        ),
        (
            "Sale.version:gte(2):and_(Sale.flag)",
            "Sale",
            "1,NULL",
            "outside declared filter",
        ),
        (
            "Sale.flag:and_(Sale.version:gte(2):and_(Sale.flag))",
            "Sale",
            "1,NULL",
            "outside declared filter",
        ),
        (
            "Sale.discount:gte(0)",
            "Sale",
            "1,NULL",
            "outside declared filter",
        ),
        (
            "Sale.discount:gte(0)",
            "Sale",
            "2,-1",
            "outside declared filter",
        ),
    ] {
        let source = SOURCE
            .replace(
                "local sales = Sale:materialized_as",
                &format!(
                    r#"
                Sale:declare("flag", tq.Bool)
                Sale:declare("discount", tq.Integer, {{when=Sale.version:gte(2)}})
                local F = Sale:filter({predicate})
                local sales = F:materialized_as"#
                ),
            )
            .replace(
                "sales.VERSION = Sale.version",
                &format!("sales.VERSION = {owner}.version\nsales.DISCOUNT = F.discount"),
            );
        let c = Case::new(&source);
        raw(&c, "
            CREATE TABLE FEED(_batch_id INTEGER,_seq INTEGER,_op TEXT,ID INTEGER,AMOUNT INTEGER,VERSION INTEGER,DISCOUNT INTEGER);
            INSERT INTO FEED VALUES(1,1,'update',17,100,2,0);
            INSERT INTO BATCHES VALUES('raw.FEED',1,'snapshot',0,1,60);
        ");
        c.run("SALES", &[]);
        // Each update obeys the base version and when contracts. Only the
        // first one violates the filter, and the final state hides it.
        raw(
            &c,
            &format!(
                "
            INSERT INTO FEED VALUES(2,1,'update',17,100,{bad}),(2,2,'update',17,100,2,0);
            INSERT INTO BATCHES VALUES('raw.FEED',2,'delta',1,2,120);
        "
            ),
        );
        reject_atomically(&c, &[], None, reason);
    }
}

#[test]
fn reset_checks_the_immutable_code_of_a_live_deal_even_as_a_physical_key() {
    let model = CODED_SALES.replace("allow_delete=true", "allow_delete=false");
    for breaking in [0, 1] {
        let c = Case::new(&model);
        raw(&c, &format!("
            CREATE TABLE FEED(_batch_id INTEGER,_seq INTEGER,_op TEXT,CODE INTEGER,ID INTEGER,VERSION INTEGER);
            INSERT INTO FEED VALUES(1,1,'update',1,17,1);
            INSERT INTO BATCHES VALUES('raw.FEED',1,'snapshot',0,1,60);
            CREATE TABLE REPLACEMENT AS SELECT * FROM FEED WHERE 0;
            INSERT INTO REPLACEMENT VALUES(1,1,'update',2,17,1),(1,2,'update',1,18,1);
            INSERT INTO BATCHES VALUES('raw.REPLACEMENT',1,'snapshot',{breaking},2,180);
        "));
        c.run("SALES", &[]);
        c.revise(&model.replace("FEED", "REPLACEMENT"));
        if breaking == 0 {
            reject_atomically(&c, &["--reset"], None, "immutable code");
        } else {
            let reset = c.run("SALES", &["--reset"]);
            assert!(reset.receipt.breaking);
            c.compare(
                "SALES",
                "ID,CODE,unixepoch(INGESTED_AT)",
                1,
                "SELECT * FROM (VALUES (17,2,60),(18,1,180))",
            );
        }
    }
}

#[test]
fn reset_tracks_the_injective_id_when_a_physical_row_code_is_reused() {
    let c = coded_sales();
    // A delete addresses a physical row and needs only CODE.
    raw(
        &c,
        "
        INSERT INTO FEED VALUES(2,1,'delete',1,NULL,NULL);
        INSERT INTO BATCHES VALUES('raw.FEED',2,'delta',0,1,120);
    ",
    );
    assert_eq!(c.run("SALES", &[]).position("FEED"), 2);
    c.compare(
        "SALES",
        "ID,CODE,unixepoch(INGESTED_AT)",
        1,
        "SELECT 19,3,60",
    );

    // The row code is stable only within its generation. On the new input
    // deal 18 owns code 1, while deal 17 returns under a different code.
    raw(
        &c,
        "
        CREATE TABLE REPLACEMENT AS SELECT * FROM FEED WHERE 0;
        INSERT INTO REPLACEMENT VALUES(1,1,'update',1,18,1),
                                      (1,2,'update',2,17,1),
                                      (1,3,'update',3,19,1);
        INSERT INTO BATCHES VALUES('raw.REPLACEMENT',1,'snapshot',0,3,180);
    ",
    );
    c.revise(&CODED_SALES.replace("FEED", "REPLACEMENT"));
    reject_atomically(&c, &[], None, "reset");
    let reset = c.run("SALES", &["--reset"]);
    assert_eq!(reset.plan.action, Action::Reset);
    assert_eq!(reset.position("REPLACEMENT"), 1);
    c.compare(
        "SALES",
        "ID,CODE,unixepoch(INGESTED_AT)",
        1,
        "SELECT * FROM (VALUES (17,2,60),(18,1,180),(19,3,60))",
    );
}

const TENANT_SALES: &str = r#"
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)

shop.Deal = tq.dimension()
local Deal = shop.Deal
Deal:declare("id", tq.product{tenant=tq.String, number=tq.Integer}, {inverse=true})
Deal:declare("version", tq.Integer)
Deal:declare("ingested_at", tq.Time)
local F = Deal:filter(Deal.id.tenant:eq("A"))
local t = F:materialized_as{
    database="dwh", table="SALES",
    changes={input={database="raw", table="FEED"}}}
t.ID = Deal.id.number
t.VERSION = Deal.version
t.INGESTED_AT = Deal.ingested_at
dwh.SALES = t
"#;

fn first_tenant_sale() -> Case {
    let c = Case::new(TENANT_SALES);
    raw(
        &c,
        "
        CREATE TABLE FEED(_batch_id INTEGER,_seq INTEGER,_op TEXT,ID INTEGER,VERSION INTEGER);
        INSERT INTO FEED VALUES(1,1,'update',17,1);
        INSERT INTO BATCHES VALUES('raw.FEED',1,'snapshot',0,1,60);
    ",
    );
    let first = c.run("SALES", &[]);
    assert_eq!(first.receipt.definition.key, ["ID"]);
    c.compare("SALES", "ID,unixepoch(INGESTED_AT)", 1, "SELECT 17,60");
    c
}

#[test]
fn a_tuple_role_fixed_by_a_filter_distinguishes_histories_across_resets() {
    let c = first_tenant_sale();

    // The physical key omits the tenant. Changing its fixed role must
    // never reinterpret the accepted prefix as a delivery of B/17.
    let other = TENANT_SALES.replace("eq(\"A\")", "eq(\"B\")");
    c.revise(&other);
    assert_eq!(c.preview("SALES").action, Action::MigrationRequired);
    reject_atomically(&c, &[], None, "identity");

    // B/17 is new. Its presence does not authorize removal of A/17.
    raw(
        &c,
        "
        CREATE TABLE DENIED AS SELECT * FROM FEED;
        CREATE TABLE OTHER AS SELECT * FROM FEED;
        INSERT INTO BATCHES VALUES('raw.DENIED',1,'snapshot',0,1,90),
                                  ('raw.OTHER',1,'snapshot',1,1,120);
    ",
    );
    c.revise(&other.replace("FEED", "DENIED"));
    reject_atomically(&c, &[], None, "reset");
    reject_atomically(&c, &["--reset"], None, "delete forbidden");
    c.revise(&other.replace("FEED", "OTHER"));
    let second = c.run("SALES", &["--reset"]);
    assert_eq!(second.position("OTHER"), 1);
    c.compare("SALES", "ID,unixepoch(INGESTED_AT)", 1, "SELECT 17,120");

    // The next accepted generation removes B/17, brings back A/17 and introduces A/18.
    raw(
        &c,
        "
        CREATE TABLE RESUMED AS SELECT * FROM FEED;
        INSERT INTO RESUMED VALUES(1,2,'update',18,1);
        INSERT INTO BATCHES VALUES('raw.RESUMED',1,'snapshot',1,2,180);
    ",
    );
    c.revise(&TENANT_SALES.replace("FEED", "RESUMED"));
    let third = c.run("SALES", &["--reset"]);
    assert_eq!(third.position("RESUMED"), 1);
    c.compare(
        "SALES",
        "ID,unixepoch(INGESTED_AT)",
        1,
        "SELECT * FROM (VALUES (17,60),(18,180))",
    );
}

fn stored_tenant() -> String {
    TENANT_SALES.replace("t.ID =", "t.TENANT = Deal.id.tenant\nt.ID =")
}

#[test]
fn stored_filter_copy_cannot_admit_another_tenant() {
    let source = stored_tenant().replace(
        "t.VERSION =",
        "t.COPY = Deal.id.tenant:eq(\"A\")\nt.VERSION =",
    );
    let c = Case::new(&source);
    raw(&c, "
        CREATE TABLE FEED(_batch_id INTEGER,_seq INTEGER,_op TEXT,TENANT TEXT,ID INTEGER,VERSION INTEGER,COPY INTEGER);
        INSERT INTO FEED VALUES(1,1,'update','A',18,1,1);
        INSERT INTO BATCHES VALUES('raw.FEED',1,'snapshot',0,1,60);
    ");
    c.run("SALES", &[]);
    // The true copy and the final absence of B/17 each hide the wrong role.
    raw(
        &c,
        "
        INSERT INTO FEED VALUES(2,1,'update','B',17,1,1),(2,2,'delete','B',17,NULL,NULL);
        INSERT INTO BATCHES VALUES('raw.FEED',2,'delta',1,2,120);
    ",
    );
    reject_atomically(&c, &[], None, "outside declared filter on tenant");
}

#[test]
fn stored_filter_copy_cannot_hide_a_contradictory_stored_operand() {
    let source = SOURCE
        .replace(
            "local sales = Sale:materialized_as",
            r#"
            local product = Sale.amount * Sale.version
            local positive = product:gt(0)
            local F = Sale:filter(positive)
            local sales = F:materialized_as"#,
        )
        .replace(
            "dwh.SALES =",
            "sales.SUB = product\nsales.COPY = positive\ndwh.SALES =",
        );
    let c = Case::new(&source);
    // COPY and the product recomputed from base fields both pass.
    // The same filter applied to the stored product must also pass.
    raw(&c, "
        CREATE TABLE FEED(_batch_id INTEGER,_seq INTEGER,_op TEXT,ID INTEGER,AMOUNT INTEGER,VERSION INTEGER,SUB INTEGER,COPY INTEGER);
        INSERT INTO FEED VALUES(1,1,'update',17,100,1,-1,1);
        INSERT INTO BATCHES VALUES('raw.FEED',1,'snapshot',0,1,60);
    ");
    reject_atomically(&c, &[], None, "outside declared filter on sub");
}

// In either representation the supplier owes the same A/17 with VERSION=1.
// Give each rejected snapshot a distinct input so no delivery is edited in place.
fn reset_fixed_role(c: &Case, model: &str, input: &str) {
    for (suffix, mutation, reason) in [
        (
            "VERSION",
            format!("UPDATE {input}_VERSION SET VERSION=2 WHERE ID=17"),
            "immutable version",
        ),
        (
            "DELETE",
            // Both snapshots start with ID 17. Close the gap in the new
            // batch so it reaches the transition check for an omitted fact.
            format!(
                "DELETE FROM {input}_DELETE WHERE ID=17;
                 UPDATE {input}_DELETE SET _seq=_seq-1"
            ),
            "delete forbidden",
        ),
    ] {
        let bad = format!("{input}_{suffix}");
        raw(
            c,
            &format!(
                "CREATE TABLE {bad} AS SELECT * FROM {input};
                 {mutation};
                 INSERT INTO BATCHES SELECT 'raw.{bad}',1,'snapshot',0,
                        (SELECT count(*) FROM {bad}),published_at
                 FROM BATCHES WHERE source='raw.{input}' AND batch_id=1;"
            ),
        );
        c.revise(&model.replace("FEED", &bad));
        reject_atomically(c, &["--reset"], None, reason);
    }
    c.revise(&model.replace("FEED", input));
    let reset = c.run("SALES", &["--reset"]);
    assert_eq!(reset.plan.action, Action::Reset);
    assert_eq!(reset.position(input), 1);
}

#[test]
fn storing_then_omitting_a_fixed_role_preserves_live_and_deleted_facts() {
    let c = first_tenant_sale();
    raw(
        &c,
        "
        INSERT INTO FEED VALUES(2,1,'update',18,1),(3,1,'delete',18,NULL);
        INSERT INTO BATCHES VALUES('raw.FEED',2,'delta',0,1,75),
                                  ('raw.FEED',3,'delta',1,1,90);
    ",
    );
    assert_eq!(c.run("SALES", &[]).position("FEED"), 3);
    c.compare(
        "SALES",
        "ID,VERSION,unixepoch(INGESTED_AT)",
        1,
        "SELECT 17,1,60",
    );

    raw(
        &c,
        "
        CREATE TABLE WIDE(_batch_id INTEGER,_seq INTEGER,_op TEXT,TENANT TEXT,ID INTEGER,VERSION INTEGER);
        INSERT INTO WIDE VALUES(1,1,'update','A',17,1),(1,2,'update','A',19,1);
        INSERT INTO BATCHES VALUES('raw.WIDE',1,'snapshot',0,2,120);
    ",
    );
    reset_fixed_role(&c, &stored_tenant(), "WIDE");
    c.compare(
        "SALES",
        "TENANT,ID,VERSION,unixepoch(INGESTED_AT)",
        2,
        "SELECT * FROM (VALUES ('A',17,1,60),('A',19,1,120))",
    );

    // A/18 was absent at reset. A/19 and A/20 have only ever been
    // observed with a physical TENANT column, and only A/20 is still live.
    raw(
        &c,
        "
        INSERT INTO WIDE VALUES(2,1,'update','A',18,1),(2,2,'delete','A',19,NULL),
                               (2,3,'update','A',20,1);
        INSERT INTO BATCHES VALUES('raw.WIDE',2,'delta',1,3,150);
    ",
    );
    assert_eq!(c.run("SALES", &[]).position("WIDE"), 2);
    c.compare(
        "SALES",
        "TENANT,ID,VERSION,unixepoch(INGESTED_AT)",
        2,
        "SELECT * FROM (VALUES ('A',17,1,60),('A',18,1,75),('A',20,1,150))",
    );

    raw(
        &c,
        "
        CREATE TABLE NARROW AS SELECT * FROM FEED WHERE 0;
        INSERT INTO NARROW VALUES(1,1,'update',17,1),(1,2,'update',18,1),
                                 (1,3,'update',19,1),(1,4,'update',20,1);
        INSERT INTO BATCHES VALUES('raw.NARROW',1,'snapshot',0,4,180);
    ",
    );
    reset_fixed_role(&c, TENANT_SALES, "NARROW");
    c.compare(
        "SALES",
        "ID,VERSION,unixepoch(INGESTED_AT)",
        1,
        "SELECT * FROM (VALUES (17,1,60),(18,1,75),(19,1,120),(20,1,150))",
    );
}

#[test]
fn expanding_then_narrowing_a_filter_matches_the_complete_tuple() {
    let c = first_tenant_sale();
    let all = stored_tenant().replace("Deal:filter(Deal.id.tenant:eq(\"A\"))", "Deal");
    raw(
        &c,
        "
        CREATE TABLE BOTH(_batch_id INTEGER,_seq INTEGER,_op TEXT,TENANT TEXT,ID INTEGER,VERSION INTEGER);
        INSERT INTO BOTH VALUES(1,1,'update','A',17,1),(1,2,'update','B',17,2);
        INSERT INTO BATCHES VALUES('raw.BOTH',1,'snapshot',0,2,120);
    ",
    );
    c.revise(&all.replace("FEED", "BOTH"));
    c.run("SALES", &["--reset"]);
    c.compare(
        "SALES",
        "TENANT,ID,VERSION,unixepoch(INGESTED_AT)",
        2,
        "SELECT * FROM (VALUES ('A',17,1,60),('B',17,2,120))",
    );

    // Only B/17 disappears. Matching by number alone would miss this removal.
    raw(
        &c,
        "
        CREATE TABLE SINGLE AS SELECT * FROM FEED;
        CREATE TABLE REDUCED AS SELECT * FROM FEED;
        INSERT INTO BATCHES VALUES('raw.SINGLE',1,'snapshot',0,1,180),
                                  ('raw.REDUCED',1,'snapshot',1,1,240);
    ",
    );
    c.revise(&TENANT_SALES.replace("FEED", "SINGLE"));
    reject_atomically(&c, &["--reset"], None, "delete forbidden");
    c.revise(&TENANT_SALES.replace("FEED", "REDUCED"));
    c.run("SALES", &["--reset"]);
    c.compare(
        "SALES",
        "ID,VERSION,unixepoch(INGESTED_AT)",
        1,
        "SELECT 17,1,60",
    );

    raw(
        &c,
        "
        CREATE TABLE RESUMED AS SELECT * FROM BOTH;
        INSERT INTO BATCHES VALUES('raw.RESUMED',1,'snapshot',0,2,300);
    ",
    );
    c.revise(&all.replace("FEED", "RESUMED"));
    c.run("SALES", &["--reset"]);
    c.compare(
        "SALES",
        "TENANT,ID,VERSION,unixepoch(INGESTED_AT)",
        2,
        "SELECT * FROM (VALUES ('A',17,1,60),('B',17,2,120))",
    );
}

fn cli_json(c: &Case, args: &[&str]) -> serde_json::Value {
    use std::{path::Path, process::Command};
    let project = Path::new(c.dwh.path().unwrap()).parent().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
        .current_dir(project)
        .args(args)
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .env("TYPEQL_EXPLORER_AUTOSTART", "0")
        .env("TYPEQL_EDITOR_BRIDGE", "0")
        .env_remove("TYPEQL_ROOT")
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

// Reading the physical table alone would miss a planner that drops the
// nullable component as if it were the entire scalar key.
fn check_tenant_rows(c: &Case, expected: &str) {
    c.compare("SALES", "ID,VERSION,unixepoch(INGESTED_AT)", 1, expected);
    let query = cli_json(c, &["sql", "model.lua", "--json"]);
    let sql = query["sql"].as_str().unwrap();
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute("ATTACH ? AS dwh", [c.dwh.path().unwrap()])
        .unwrap();
    let projected = format!(
        "SELECT q.native_number,q.version,unixepoch(q.ingested_at) FROM ({sql}) q ORDER BY 1"
    );
    assert_eq!(
        rows(&db, &projected),
        rows(&c.raw, &format!("{expected} ORDER BY 1")),
        "{sql}"
    );
}

fn check_nullable_role_uniqueness(c: &Case) {
    let checks = cli_json(c, &["data-tests", "dwh.SALES"]);
    let tests = checks.as_array().unwrap();
    assert!(!tests.iter().any(|t| t["check"] == "fact_key"), "{checks}");
    let sql = tests
        .iter()
        .find(|t| t["check"] == "row_key")
        .and_then(|t| t["sql"].as_str())
        .unwrap_or_else(|| panic!("{checks}"));

    // Duplicate the NULL role only in a private copy without the writer's
    // unique index. The violation is a repeated key with two observations.
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute("ATTACH ? AS accepted", [c.dwh.path().unwrap()])
        .unwrap();
    db.execute_batch(
        "ATTACH ':memory:' AS dwh;
                      CREATE TABLE dwh.SALES AS SELECT * FROM accepted.SALES;",
    )
    .unwrap();
    assert!(rows(&db, sql).is_empty(), "{sql}");
    db.execute_batch("INSERT INTO dwh.SALES SELECT * FROM accepted.SALES WHERE ID IS NULL;")
        .unwrap();
    assert_eq!(
        rows(&db, sql),
        [vec![Value::Null, Value::Integer(2)]],
        "{sql}"
    );
}

#[test]
fn nullable_tuple_role_is_a_fact_for_ingestion_sql_and_data_checks() {
    let model = TENANT_SALES
        .replace("number=tq.Integer", "number=tq.Integer | nil")
        .replace(
            "changes={input=",
            "changes={allow_delete=true, mutable={VERSION=true}, input=",
        )
        + r#"
Deal.native_number = Deal.id.number
return F:with_namespace(shop:only{"native_number","version","ingested_at"})
"#;
    let c = Case::new(&model);
    raw(
        &c,
        "
        CREATE TABLE FEED(_batch_id INTEGER,_seq INTEGER,_op TEXT,ID INTEGER,VERSION INTEGER);
        INSERT INTO FEED VALUES(1,1,'update',NULL,1),(1,2,'update',17,3);
        INSERT INTO BATCHES VALUES('raw.FEED',1,'snapshot',0,2,60);
    ",
    );
    let first = c.run("SALES", &[]);
    assert_eq!(first.receipt.definition.key, ["ID"]);
    check_tenant_rows(&c, "SELECT * FROM (VALUES (NULL,1,60),(17,3,60))");
    check_nullable_role_uniqueness(&c);

    raw(
        &c,
        "
        INSERT INTO FEED VALUES(2,1,'update',NULL,2);
        INSERT INTO BATCHES VALUES('raw.FEED',2,'delta',0,1,120);
    ",
    );
    let changes = c.run("SALES", &[]).receipt.counters;
    assert_eq!(
        (changes.updated, changes.inserted, changes.deleted),
        (1, 0, 0)
    );
    check_tenant_rows(&c, "SELECT * FROM (VALUES (NULL,2,60),(17,3,60))");

    raw(
        &c,
        "
        INSERT INTO FEED VALUES(3,1,'delete',NULL,NULL);
        INSERT INTO BATCHES VALUES('raw.FEED',3,'delta',0,1,180);
    ",
    );
    assert_eq!(c.run("SALES", &[]).receipt.counters.deleted, 1);
    check_tenant_rows(&c, "SELECT 17,3,60");
    raw(
        &c,
        "
        INSERT INTO FEED VALUES(4,1,'update',NULL,4);
        INSERT INTO BATCHES VALUES('raw.FEED',4,'delta',0,1,240);
    ",
    );
    assert_eq!(c.run("SALES", &[]).receipt.counters.inserted, 1);
    check_tenant_rows(&c, "SELECT * FROM (VALUES (NULL,4,60),(17,3,60))");

    raw(
        &c,
        "
        CREATE TABLE OTHER AS SELECT * FROM FEED WHERE 0;
        INSERT INTO OTHER VALUES(1,1,'update',NULL,1);
        INSERT INTO BATCHES VALUES('raw.OTHER',1,'snapshot',0,1,300);
    ",
    );
    c.revise(
        &model
            .replace("eq(\"A\")", "eq(\"B\")")
            .replace("FEED", "OTHER"),
    );
    assert_eq!(c.run("SALES", &["--reset"]).position("OTHER"), 1);
    check_tenant_rows(&c, "SELECT NULL,1,300");

    raw(
        &c,
        "
        INSERT INTO OTHER VALUES(2,1,'update',NULL,1),(2,2,'update',NULL,2);
        INSERT INTO BATCHES VALUES('raw.OTHER',2,'snapshot',0,2,360);
    ",
    );
    reject_atomically(&c, &[], None, "duplicate key");
}
