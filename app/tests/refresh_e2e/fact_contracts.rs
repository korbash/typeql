//! Replay the documented input with the real CLI and SQLite executor. The
//! independent full calculation sees only the supplier's tables and registry.
use super::{fixture::Run, rows, Action, Case, Integer, Null, Real};
use rusqlite::params;

const REPORTS: &str = r#"
local modern = Modern:materialized_as {
    database = "dwh", table = "MODERN", refresh = {mode = "incremental"},
}
modern.ID = Modern.id
modern.VERSION = Modern.version
modern.INGESTED_AT = Modern.ingested_at
modern.AMOUNT = Modern.amount
modern.DISCOUNT = Modern.discount
modern.CURRENCY = Modern.currency
dwh.MODERN = modern

local totals = tq.Unit:materialized_as {
    database = "dwh", table = "TOTALS", refresh = {mode = "incremental"},
}
totals.ALL_AMOUNT = Deal.amount:sum()
totals.MODERN_AMOUNT = Modern.amount:sum()
dwh.TOTALS = totals
"#;

fn model() -> &'static str {
    documented_lua(0)
}

pub(super) fn documented_lua(index: usize) -> &'static str {
    let source = include_str!("../../../docs/fact-contracts.md");
    let block = source.split("```lua\n").nth(index + 1).unwrap();
    block.split_once("```").unwrap().0
}

const NINE: &str = "2026-01-01T09:00:00Z";
const TEN: &str = "2026-01-01T10:00:00Z";
const ELEVEN: &str = "2026-01-01T11:00:00Z";

const INPUT: &str = r#"
CREATE TABLE DEALS_V1(_batch_id INTEGER, _seq INTEGER, _op TEXT, ID INTEGER,
    AMOUNT REAL, _updated_at INTEGER, PRIMARY KEY(_batch_id,_seq));
CREATE TABLE DEALS_V2(_batch_id INTEGER, _seq INTEGER, _op TEXT, ID INTEGER,
    VERSION INTEGER, AMOUNT REAL, DISCOUNT REAL, CURRENCY TEXT, _updated_at INTEGER,
    PRIMARY KEY(_batch_id,_seq));
CREATE TABLE DEALS_V3(_batch_id INTEGER, _seq INTEGER, _op TEXT, NUMBER INTEGER,
    V INTEGER, PRICE REAL, REBATE REAL, CODE TEXT, _updated_at INTEGER,
    PRIMARY KEY(_batch_id,_seq));

CREATE TEMP VIEW published AS
    WITH events(schema_version,batch_id,seq,op,id,version,amount,discount,currency) AS (
        SELECT 1,_batch_id,_seq,_op,ID,1,AMOUNT,NULL,NULL FROM DEALS_V1
        UNION ALL
        SELECT 2,_batch_id,_seq,_op,ID,VERSION,AMOUNT,DISCOUNT,CURRENCY FROM DEALS_V2
        UNION ALL
        SELECT 3,_batch_id,_seq,_op,NUMBER,V,PRICE,REBATE,CODE FROM DEALS_V3
    )
    SELECT e.*, b.published_at FROM events e JOIN BATCHES b USING (schema_version,batch_id)
    WHERE b.source='raw.DEALS';
-- First update by delivery order across *all* snapshots, even for a deleted id.
CREATE TEMP VIEW arrivals AS
    SELECT id, CASE typeof(published_at)
                 WHEN 'integer' THEN strftime('%Y-%m-%dT%H:%M:%S.000000000Z',published_at,'unixepoch')
                 ELSE published_at
               END AS ingested_at
    FROM (SELECT *, row_number() OVER (PARTITION BY id ORDER BY batch_id,seq) AS n
          FROM published WHERE op='update') WHERE n=1;
-- Last operation since the last snapshot determines the current value.
CREATE TEMP VIEW expected AS
    SELECT id, version, ingested_at, amount, discount, currency
    FROM (SELECT *, row_number() OVER (PARTITION BY id ORDER BY batch_id DESC,seq DESC) AS n
          FROM published WHERE batch_id >= (
              SELECT max(batch_id) FROM BATCHES WHERE source='raw.DEALS' AND kind='snapshot'))
    JOIN arrivals USING(id) WHERE n=1 AND op='update';
"#;

fn case(source: &str) -> Case {
    let c = Case::new(source);
    c.enable_schemas();
    c.raw.execute_batch(INPUT).unwrap();
    c.register_schema(
        "raw.DEALS",
        1,
        "DEALS_V1",
        r#"{"ID":"ID","AMOUNT":"AMOUNT","VERSION":1,"DISCOUNT":null,"CURRENCY":null}"#,
    );
    c.register_schema(
        "raw.DEALS", 2, "DEALS_V2",
        r#"{"ID":"ID","VERSION":"VERSION","AMOUNT":"AMOUNT","DISCOUNT":"DISCOUNT","CURRENCY":"CURRENCY"}"#,
    );
    c.register_schema(
        "raw.DEALS",
        3,
        "DEALS_V3",
        r#"{"ID":"NUMBER","VERSION":"V","AMOUNT":"PRICE","DISCOUNT":"REBATE","CURRENCY":"CODE"}"#,
    );
    c
}

fn publish(c: &Case, id: u64, schema: u64, kind: &str, breaking: bool, at: &str, values: &str) {
    c.trace(&format!(
        "batch={id} format={schema} {at} {kind} breaking={breaking} {values}"
    ));
    // The supplier clock is deliberately unrelated to published_at.
    c.raw
        .execute(
            &format!("INSERT INTO DEALS_V{schema} SELECT ?1, *, 42 FROM (VALUES {values})"),
            [id],
        )
        .unwrap();
    // Keep fractional RFC 3339 values intact at the day boundary.
    let registry = format!(
        "INSERT INTO BATCHES(source,batch_id,kind,breaking,rows,published_at,schema_version)
         SELECT 'raw.DEALS',?1,?2,?3,count(*),
                CASE WHEN instr(?4,'.') > 0 THEN ?4 ELSE unixepoch(?4) END, ?5
         FROM DEALS_V{schema} WHERE _batch_id=?1"
    );
    c.raw
        .execute(&registry, params![id, kind, breaking, at, schema])
        .unwrap();
}

fn example(c: &Case, batch: u64) {
    match batch {
        1 => publish(c, 1, 1, "snapshot", false, NINE, "(1,'update',17,100)"),
        2 => publish(
            c,
            2,
            2,
            "delta",
            false,
            TEN,
            "(1,'update',17,1,110,NULL,NULL), (2,'update',18,2,80,0,NULL)",
        ),
        3 => publish(
            c,
            3,
            2,
            "delta",
            true,
            ELEVEN,
            "(1,'update',17,2,110,5,NULL)",
        ),
        _ => unreachable!(),
    }
}

const FIELDS: &str = "ID,VERSION,INGESTED_AT,AMOUNT,DISCOUNT,CURRENCY";

fn ingest(c: &Case, batch: u64) -> Run {
    let run = c.run("DEALS", &[]);
    assert_eq!(run.position("DEALS"), batch);
    c.compare("DEALS", FIELDS, 1, "SELECT * FROM expected");
    run
}

fn reports(c: &Case, action: Action) {
    let flags = if action == Action::Full {
        &["--full"][..]
    } else {
        &[]
    };
    for table in ["MODERN", "TOTALS"] {
        let run = c.run(table, flags);
        assert_eq!(run.plan.action, action, "{table}");
        if action == Action::Full {
            let counts = run.receipt.counters;
            assert_eq!((counts.inserted, counts.updated, counts.deleted), (0, 0, 0));
        }
    }
    c.compare(
        "MODERN",
        FIELDS,
        1,
        "SELECT * FROM expected WHERE version >= 2",
    );
    c.compare(
        "TOTALS",
        "ALL_AMOUNT,MODERN_AMOUNT",
        0,
        "SELECT sum(amount),sum(amount) FILTER (WHERE version >= 2) FROM expected",
    );
}

#[test]
fn documented_amounts_membership_and_arrivals_match_after_each_cut_and_one_run() {
    for together in [false, true] {
        let c = case(&model().replace("return Modern", REPORTS));
        for batch in 1..=3 {
            example(&c, batch);
            if together && batch < 3 {
                continue;
            }
            let run = ingest(&c, batch);
            assert_eq!(run.receipt.breaking, batch == 3);
            reports(
                &c,
                if together || batch == 1 {
                    Action::Initial
                } else {
                    Action::Incremental
                },
            );
            let expected = match batch {
                1 => vec![Real(100.), Null],
                2 => vec![Real(190.), Real(80.)],
                _ => vec![Real(190.), Real(190.)],
            };
            assert_eq!(
                rows(&c.dwh, "SELECT ALL_AMOUNT,MODERN_AMOUNT FROM TOTALS"),
                [expected]
            );
            reports(&c, Action::Full);
        }
        let state = || {
            (
                rows(&c.dwh, "SELECT * FROM DEALS ORDER BY ID"),
                rows(
                    &c.dwh,
                    "SELECT * FROM DEALS_CHANGES ORDER BY version,new_ID",
                ),
            )
        };
        let before = state();
        assert_eq!(ingest(&c, 3).plan.action, Action::Verify);
        assert_eq!(state(), before);
        if !together {
            assert_eq!(
                rows(
                    &c.dwh,
                    "SELECT changed_VERSION,changed_AMOUNT,changed_DISCOUNT,changed_INGESTED_AT
                     FROM DEALS_CHANGES WHERE old_VERSION=1 AND new_VERSION=2"
                ),
                [vec![Integer(1), Integer(0), Integer(1), Integer(0)]]
            );
            assert_eq!(
                rows(&c.dwh, "SELECT changed_ALL_AMOUNT,changed_MODERN_AMOUNT FROM TOTALS_CHANGES WHERE old_MODERN_AMOUNT=80"),
                [vec![Integer(0), Integer(1)]]
            );
        }
    }
}

#[test]
fn mixed_snapshot_survives_a_physical_schema_change_without_logical_writes() {
    let c = case(&model().replace("return Modern", REPORTS));
    // The open contract admits version 4. It has no matching schema number.
    let mixed = "(1,'update',17,1,100,NULL,NULL),
                 (2,'update',18,2,80,0,NULL),
                 (3,'update',19,3,20,1,'EUR'),
                 (4,'update',20,4,50,2,'USD')";
    publish(&c, 1, 2, "snapshot", false, TEN, mixed);
    ingest(&c, 1);
    reports(&c, Action::Initial);
    let state = || {
        ["DEALS", "MODERN", "TOTALS"].map(|table| {
            (
                rows(&c.dwh, &format!("SELECT * FROM {table} ORDER BY 1")),
                rows(&c.dwh, &format!("SELECT count(*) FROM {table}_CHANGES")),
            )
        })
    };
    let before = state();
    publish(&c, 2, 3, "snapshot", false, "2026-01-02T10:00:00Z", mixed);
    let run = ingest(&c, 2);
    assert_eq!(run.receipt.counters.written, 0);
    reports(&c, Action::Incremental);
    assert_eq!(state(), before);
}

fn reject_without_publication(c: &Case, failure: Option<&str>, diagnostic: &str) {
    // PRAGMA data_version sees any commit by the other connection, including
    // writes to first-seen keys, positions or receipts without any live changes.
    let state = || {
        (
            rows(&c.dwh, "PRAGMA data_version"),
            rows(&c.dwh, "SELECT * FROM DEALS ORDER BY ID"),
            rows(&c.dwh, "SELECT batch_id FROM _tq_batches ORDER BY batch_id"),
        )
    };
    let before = state();
    let error = c.reject("DEALS", failure);
    assert!(error.contains(diagnostic), "expected {diagnostic}: {error}");
    assert_eq!(state(), before);
}

#[test]
fn a_new_format_and_breaking_cannot_skip_a_source_batch() {
    let c = case(model());
    example(&c, 1);
    ingest(&c, 1);
    example(&c, 3);
    reject_without_publication(&c, None, "gap");
}

#[test]
fn every_update_must_satisfy_the_contract_even_if_superseded_or_breaking() {
    // Start fresh each time. A rejected published batch cannot be corrected in place.
    for (kind, breaking, values, diagnostic) in [
        (
            "delta",
            false,
            "(1,'update',17,2,110,5,NULL)",
            "immutable VERSION",
        ),
        ("delta", true, "(1,'update',17,2,110,NULL,NULL)", "DISCOUNT"),
        (
            "delta",
            true,
            "(1,'update',18,2,80,0,NULL),
             (2,'update',17,2,110,NULL,NULL),
             (3,'update',17,2,110,5,NULL)",
            "DISCOUNT",
        ),
        (
            "delta",
            true,
            "(1,'update',18,1,80,0,NULL),
             (2,'delete',18,NULL,NULL,NULL,NULL)",
            "DISCOUNT",
        ),
        (
            "snapshot",
            true,
            "(1,'update',17,1,100,NULL,NULL),
             (2,'update',18,2,80,0,'EUR')",
            "CURRENCY",
        ),
        (
            "snapshot",
            true,
            "(1,'update',17,3,100,10,NULL)",
            "CURRENCY",
        ),
        (
            "delta",
            true,
            "(1,'update',17,NULL,100,NULL,NULL)",
            "missing VERSION",
        ),
        (
            "delta",
            true,
            "(1,'update',17,1.5,100,NULL,NULL)",
            "invalid type for VERSION",
        ),
        (
            "delta",
            true,
            "(1,'update',17,0,100,NULL,NULL)",
            "invalid version for VERSION",
        ),
        (
            "delta",
            true,
            "(1,'update',17,-1,100,NULL,NULL)",
            "invalid version for VERSION",
        ),
    ] {
        let c = case(model());
        example(&c, 1);
        ingest(&c, 1);
        publish(&c, 2, 2, kind, breaking, "2026-01-02T10:00:00Z", values);
        reject_without_publication(&c, None, diagnostic);
    }
}

#[test]
fn closed_version_set_survives_breaking_and_mutable_version_allows_downgrades() {
    let closed = documented_lua(1);
    let source = model()
        .replace("Deal:declare(\"version\", tq.Integer)", closed)
        .replace(
            "mutable = {",
            "mutable = {VERSION = true, CURRENCY = true, ",
        );
    let c = case(&source);
    publish(
        &c,
        1,
        2,
        "snapshot",
        false,
        NINE,
        "(1,'update',17,3,100,0,'GBP')",
    );
    ingest(&c, 1);
    publish(
        &c,
        2,
        2,
        "delta",
        false,
        TEN,
        "(1,'update',17,1,100,NULL,NULL)",
    );
    ingest(&c, 2);
    publish(
        &c,
        3,
        2,
        "delta",
        true,
        ELEVEN,
        "(1,'update',17,4,100,0,'GBP')",
    );
    reject_without_publication(&c, None, "invalid version for VERSION");
}

#[test]
fn optional_discount_inside_a_condition_is_forbidden_when_condition_is_null() {
    let source = model()
        .replace("\"amount\", tq.Number", "\"amount\", tq.Number | nil")
        .replace(
            "\"discount\", tq.Number, {when = Deal.version:gte(2)",
            "\"discount\", tq.Number | nil, {when = Deal.version:is(2, 3):and_(Deal.amount:gt(0))",
        );
    let c = case(&source);
    publish(
        &c,
        1,
        2,
        "snapshot",
        false,
        NINE,
        "(1,'update',17,2,100,NULL,NULL),
         (2,'update',18,2,NULL,NULL,NULL),
         (3,'update',19,3,100,0,'EUR')",
    );
    ingest(&c, 1);
    publish(
        &c,
        2,
        2,
        "delta",
        true,
        "2026-01-02T10:00:00Z",
        "(1,'update',18,2,NULL,0,NULL)",
    );
    reject_without_publication(&c, None, "DISCOUNT");
}

#[test]
fn first_day_survives_failure_and_deletion_even_inside_a_batch() {
    let source = model()
        .replace("mutable = {", "allow_delete = true, mutable = {")
        .replace(
            "return Modern",
            r#"
local First = Deal:filter(Deal.ingested_at:to_day():eq(tq.value(tq.Day, "2026-01-01")))
local first = First:materialized_as {
    database = "dwh", table = "FIRST_DAY", refresh = {mode = "incremental"},
}
first.ID = First.id
first.AMOUNT = First.amount
dwh.FIRST_DAY = first
"#,
        );
    let c = case(&source);
    let check = |batch| {
        ingest(&c, batch);
        c.run("FIRST_DAY", &[]);
        c.compare(
            "FIRST_DAY",
            "ID,AMOUNT",
            1,
            "SELECT id,amount FROM expected WHERE substr(ingested_at,1,10)='2026-01-01'",
        );
    };
    example(&c, 1);
    check(1);
    publish(
        &c,
        2,
        2,
        "delta",
        false,
        "2026-01-01T23:59:59.999999999Z",
        "(1,'delete',17,NULL,NULL,NULL,NULL),
         (2,'update',18,2,80,0,NULL),
         (3,'delete',18,NULL,NULL,NULL,NULL),
         (4,'delete',19,NULL,NULL,NULL,NULL)",
    );
    reject_without_publication(&c, Some("before_commit"), "before_commit");
    check(2);
    assert!(rows(&c.dwh, "SELECT * FROM DEALS").is_empty());
    assert_eq!(ingest(&c, 2).plan.action, Action::Verify);

    // 17 and 18 retain yesterday's publication times. 19 has only had a
    // delete, so this is its first arrival.
    publish(
        &c,
        3,
        2,
        "delta",
        false,
        "2026-01-02T00:00:00Z",
        "(1,'update',17,1,110,NULL,NULL),
         (2,'update',18,2,85,5,NULL),
         (3,'update',19,3,120,0,'USD')",
    );
    check(3);
    // An earlier timestamp in a later batch must not win over batch order.
    publish(
        &c,
        4,
        2,
        "delta",
        false,
        "2025-12-31T23:00:00Z",
        "(1,'update',17,1,115,NULL,NULL),
         (2,'update',19,3,125,0,'USD')",
    );
    check(4);
    assert_eq!(
        rows(&c.dwh, "SELECT ID FROM FIRST_DAY ORDER BY ID"),
        [vec![Integer(17)], vec![Integer(18)]]
    );
}

const BUYER_SOURCE: &str = r#"
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)

shop.User = tq.dimension()
local User = shop.User
User:declare("id", tq.Integer, {inverse = true})
local users = tq.catalog{schema = User, rows = {{ID = 7}, {ID = 8}}}
users.ID = User.id
dwh.USERS = users

shop.Deal = tq.dimension()
local Deal = shop.Deal
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("version", tq.Integer)
Deal:declare("ingested_at", tq.Time)
Deal:declare("amount", tq.Number | nil)
Deal:declare("buyer", User, {when = Deal.version:gte(2)})
local deals = Deal:materialized_as {
    database = "dwh", table = "DEALS",
    changes = {input = {database = "raw", table = "EVENTS"}},
}
deals.ID = Deal.id
deals.VERSION = Deal.version
deals.INGESTED_AT = Deal.ingested_at
deals.AMOUNT = Deal.amount
deals.BUYER_ID = Deal.buyer.id
dwh.DEALS = deals
"#;

#[test]
fn conditional_buyer_requires_both_applicability_and_a_real_catalog_key() {
    let by_version = "Deal.version:gte(2)";
    for (condition, invalid, diagnostic) in [
        (by_version, "17,1,NULL,7", "condition violated for BUYER_ID"),
        (
            "Deal.amount:gt(0)",
            "17,1,NULL,7",
            "condition violated for BUYER_ID",
        ),
        (
            by_version,
            "17,2,100,NULL",
            "condition violated for BUYER_ID",
        ),
        (by_version, "17,2,100,99", "BUYER_ID"),
    ] {
        let c = Case::new(&BUYER_SOURCE.replace(by_version, condition));
        c.raw
            .execute_batch(&format!(
                "CREATE TABLE EVENTS(_batch_id INTEGER, _seq INTEGER, _op TEXT, ID INTEGER,
                 VERSION INTEGER, AMOUNT REAL, BUYER_ID INTEGER, PRIMARY KEY(_batch_id,_seq));
                 INSERT INTO EVENTS VALUES (1,1,'update',17,1,NULL,NULL),
                                           (1,2,'update',18,2,80,7),
                                           (2,1,'update',{invalid});"
            ))
            .unwrap();
        c.publish("EVENTS", 1, "snapshot", false);
        c.run("DEALS", &[]);
        assert_eq!(
            rows(&c.dwh, "SELECT ID,BUYER_ID FROM DEALS ORDER BY ID"),
            [vec![Integer(17), Null], vec![Integer(18), Integer(7)]]
        );
        c.publish("EVENTS", 2, "delta", true);
        reject_without_publication(&c, None, diagnostic);
    }
}

#[test]
fn reset_compares_renamed_references_only_through_the_same_target_key() {
    let immutable = Some("immutable customer_id");
    let incompatible = Some("cannot verify transitions for customer_id");
    for (conditional, target, buyer, breaking, error) in [
        (true, "shop.User", 7, false, None),
        (true, "shop.User", 8, false, immutable),
        (true, "shop.User", 8, true, None),
        (false, "shop.User", 8, false, immutable),
        // The same integer on another root does not identify the same buyer.
        (false, "shop.Account", 7, false, incompatible),
        (true, "shop.Account", 7, true, None),
    ] {
        let original = if conditional {
            BUYER_SOURCE.to_owned()
        } else {
            BUYER_SOURCE.replace(", {when = Deal.version:gte(2)}", "")
        };
        let c = Case::new(&original);
        c.raw
            .execute_batch(&format!(
                "CREATE TABLE EVENTS(_batch_id INTEGER, _seq INTEGER, _op TEXT, ID INTEGER,
             VERSION INTEGER, AMOUNT REAL, BUYER_ID INTEGER, PRIMARY KEY(_batch_id,_seq));
             CREATE TABLE EVENTS2(_batch_id INTEGER, _seq INTEGER, _op TEXT, ID INTEGER,
             VERSION INTEGER, AMOUNT REAL, CUSTOMER_ID INTEGER, PRIMARY KEY(_batch_id,_seq));
             INSERT INTO EVENTS VALUES(1,1,'update',18,2,80,7);
             INSERT INTO EVENTS2 VALUES(1,1,'update',18,2,80,{buyer});"
            ))
            .unwrap();
        c.publish("EVENTS", 1, "snapshot", false);
        let first = c.run("DEALS", &[]);
        c.revise(
            &original
                .replace("EVENTS", "EVENTS2")
                .replace("BUYER_ID", "CUSTOMER_ID")
                .replace("\"buyer\", User", "\"buyer\", User | nil")
                .replace("shop.User", target),
        );
        c.publish("EVENTS2", 1, "snapshot", breaking);
        if let Some(reason) = error {
            let before = rows(&c.dwh, "PRAGMA data_version");
            let output = c.invoke("DEALS", &["--reset"], None);
            assert!(!output.status.success(), "{output:?}");
            let diagnostic = format!(
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
            .to_lowercase();
            assert!(diagnostic.contains(reason), "{diagnostic}");
            assert_eq!(rows(&c.dwh, "PRAGMA data_version"), before);
            continue;
        }
        let reset = c.run("DEALS", &["--reset"]);
        let previous = &first.receipt.definition.fact.as_ref().unwrap().declarations["BUYER_ID"];
        let current = &reset.receipt.definition.fact.as_ref().unwrap().declarations["CUSTOMER_ID"];
        assert_eq!(current.identity, previous.identity);
        assert!(current.reference.is_some());
        assert_eq!(
            current.reference == previous.reference,
            target == "shop.User"
        );
        assert_eq!(
            rows(&c.dwh, "SELECT ID,CUSTOMER_ID FROM DEALS"),
            [vec![Integer(18), Integer(buyer)]]
        );
    }
}

#[test]
fn when_uses_the_first_arrival_at_nanosecond_precision() {
    const BEFORE: &str = "2026-01-02T00:00:00.000000000Z";
    const CUTOFF: &str = "2026-01-02T00:00:00.000000001Z";
    const AFTER: &str = "2026-01-02T00:00:00.000000002Z";
    let source = model().replace(
        "when = Deal.version:gte(2)",
        &format!(r#"when = Deal.ingested_at:gte(tq.value(tq.Time, "{CUTOFF}"))"#),
    );
    for (together, at, invalid) in [
        // The current publication would allow a discount for 17, but its first one forbids it.
        (false, AFTER, "(1,'update',17,1,110,0,NULL)"),
        // 18 arrived exactly at the inclusive boundary. A backdated batch cannot remove the obligation.
        (true, BEFORE, "(1,'update',18,1,80,NULL,NULL)"),
    ] {
        let c = case(&source);
        publish(
            &c,
            1,
            2,
            "snapshot",
            false,
            BEFORE,
            "(1,'update',17,1,100,NULL,NULL)",
        );
        if !together {
            ingest(&c, 1);
        }
        publish(
            &c,
            2,
            2,
            "delta",
            false,
            CUTOFF,
            "(1,'update',17,1,105,NULL,NULL),
             (2,'update',18,1,80,0,NULL)",
        );
        if !together {
            ingest(&c, 2);
        }
        publish(
            &c,
            3,
            2,
            "delta",
            false,
            AFTER,
            "(1,'update',17,1,110,NULL,NULL),
             (2,'update',19,1,60,5,NULL)",
        );
        ingest(&c, 3);
        assert_eq!(
            rows(&c.dwh, "SELECT ID,DISCOUNT FROM DEALS ORDER BY ID"),
            [
                vec![Integer(17), Null],
                vec![Integer(18), Real(0.)],
                vec![Integer(19), Real(5.)]
            ]
        );
        publish(&c, 4, 2, "delta", true, at, invalid);
        reject_without_publication(&c, None, "DISCOUNT");
    }
}

#[test]
fn a_null_only_currency_column_accepts_text_after_the_version_set_expands() {
    let expanded = model().replace("Deal:declare(\"version\", tq.Integer)", documented_lua(1));
    let initial = expanded.replace(" | v(3)", "");
    assert_ne!(initial, expanded, "expected the documented version union");
    let start = || {
        let c = case(&initial);
        publish(
            &c,
            1,
            2,
            "snapshot",
            false,
            NINE,
            "(1,'update',17,1,100,NULL,NULL),
             (2,'update',18,2,80,0,NULL)",
        );
        let accepted = ingest(&c, 1);
        (c, accepted)
    };
    // Null-only still means that raw values must be checked before masking.
    let (rejected, _) = start();
    publish(
        &rejected,
        2,
        2,
        "delta",
        true,
        TEN,
        "(1,'update',18,2,80,0,'EUR')",
    );
    reject_without_publication(&rejected, None, "CURRENCY");

    let (c, first) = start();
    let layout = || {
        rows(
            &c.dwh,
            "SELECT name,type,[notnull] FROM pragma_table_info('DEALS') ORDER BY cid",
        )
    };
    let original = layout();
    assert_eq!(
        rows(
            &c.dwh,
            "SELECT count(*) FROM pragma_table_info('DEALS')
                      WHERE name='CURRENCY' AND type='TEXT' AND [notnull]=0"
        ),
        [vec![Integer(1)]]
    );
    c.revise(&expanded);
    let revised = ingest(&c, 1);
    assert_eq!(
        revised.receipt.publication.generation,
        first.receipt.publication.generation
    );
    assert!(revised.plan.migration.added.is_empty());
    assert_eq!(layout(), original);

    publish(
        &c,
        2,
        2,
        "delta",
        false,
        TEN,
        "(1,'update',19,3,60,0,'EUR')",
    );
    let next = ingest(&c, 2);
    assert_eq!(
        next.receipt.publication.generation,
        first.receipt.publication.generation
    );
    assert_eq!(next.receipt.counters.inserted, 1);
    assert_eq!(layout(), original);
}
