//! Replay the documented input with the real CLI and SQLite executor. The
//! independent full calculation sees only the supplier's tables and registry.
use super::revisioned::producer;
use super::{fixture::Run, rows, Action, Case, Integer, Null, Real};

const REPORTS: &str = r#"
local modern = Modern:materialized_as {
    database = "dwh", table = "MODERN", refresh = {mode = "incremental"},
}
modern.ID = Modern.id.key[1]
modern.VERSION = Modern.version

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

fn model() -> String {
    let example = include_str!("../../../docs/fact-contracts.md")
        .split("```lua target\n")
        .nth(1)
        .unwrap()
        .split_once("```")
        .unwrap()
        .0;
    let users = super::revisioned::model();
    let bindings = users
        .split_once("local U = history.User")
        .unwrap()
        .1
        .split_once("local H = history.Deal")
        .unwrap()
        .0;
    example.replace("return Modern",&format!(r#"
local dwh=tq.namespace("dwh")
local U = history.User{bindings}
local H=history.Deal
local states=H:materialized_as{{database="dwh",table="DEAL_HISTORY",changes={{input={{database="raw",table="EVENTS"}}}}}}
states.id=H.key.id.key[1]
states.revision=H.revision
states.VERSION=H.version
states.GENERATION=H.batch.generation
states.BATCH_ID=H.batch.batch_id
states.BUYER_ID=H.buyer.id.key[1]
states.AMOUNT=H.amount
states.DISCOUNT=H.discount
states.CURRENCY=H.currency
dwh.DEAL_HISTORY=states
local current=Deal:materialized_as{{database="dwh",table="DEALS",refresh={{mode="incremental"}}}}
current.ID=Deal.id.key[1]
current.VERSION=Deal.version
current.AMOUNT=Deal.amount
current.DISCOUNT=Deal.discount
current.CURRENCY=Deal.currency
dwh.DEALS=current
{REPORTS}
"#))
}
fn case() -> Case {
    with_model(&model(), false)
}
fn with_model(source: &str, early_currency: bool) -> Case {
    let c = Case::empty(source);
    producer::schema(&c.raw);
    c.raw.execute_batch("INSERT INTO USERS_V1 VALUES(1,7,1,'seven');
 CREATE TABLE EARLY(_batch_id INTEGER NOT NULL,id INTEGER NOT NULL,revision INTEGER NOT NULL, BUYER_ID INTEGER NOT NULL, AMOUNT REAL NOT NULL);
 CREATE TABLE LATER(_batch_id INTEGER NOT NULL,id INTEGER NOT NULL,revision INTEGER NOT NULL, BUYER_ID INTEGER NOT NULL, AMOUNT REAL NOT NULL, DISCOUNT REAL NOT NULL);
 CREATE TABLE LATEST(_batch_id INTEGER NOT NULL,id INTEGER NOT NULL,revision INTEGER NOT NULL, BUYER_ID INTEGER NOT NULL, AMOUNT REAL NOT NULL, DISCOUNT REAL NOT NULL,CURRENCY TEXT NOT NULL);
 CREATE TABLE GONE(_batch_id INTEGER NOT NULL,id INTEGER NOT NULL,revision INTEGER NOT NULL);
 CREATE TEMP VIEW expected AS WITH states AS (
 SELECT _batch_id,id,revision,1 version,amount,NULL discount,NULL currency FROM EARLY
 UNION ALL SELECT _batch_id,id,revision,2,amount,discount,NULL FROM LATER
 UNION ALL SELECT _batch_id,id,revision,3,amount,discount,currency FROM LATEST
 UNION ALL SELECT _batch_id,id,revision,NULL,NULL,NULL,NULL FROM GONE),
 ranked AS (SELECT s.*,row_number() OVER(PARTITION BY id ORDER BY revision DESC) AS priority FROM states s JOIN BATCHES b ON b.source='raw.EVENTS' AND b.batch_id=s._batch_id)
 SELECT id,version,amount,discount,currency FROM ranked WHERE priority=1 AND version IS NOT NULL;").unwrap();
    if early_currency {
        c.raw
            .execute_batch("ALTER TABLE EARLY ADD COLUMN CURRENCY TEXT")
            .unwrap();
    }
    for (i, name) in ["GONE", "EARLY", "LATER", "LATEST"].into_iter().enumerate() {
        c.register_schema("EVENTS", 10 + i as u64, i as u64, name, None);
    }
    producer::manifest(&c.raw, "USERS", 1, false, &[1]);
    c.run("USER_HISTORY", &[]);
    c
}
#[test]
fn a_null_only_currency_column_accepts_text_after_the_version_set_expands() {
    // The column has a scalar carrier even before V3 arrives. V1 forbids
    // currency for nonnegative amounts and V2 has no currency field.
    let expanded = model().replace(
        "V2:declare",
        r#"V1:declare("currency",tq.String | nil,{when=V1.amount:lt(0)})
V2:declare"#,
    );
    let initial = expanded
        .lines()
        .filter(|line| !line.starts_with("V3:"))
        .collect::<Vec<_>>()
        .join("\n")
        .replace("V1, V2, V3", "V1, V2")
        .replace(", DealState(3)", "");
    let start = || {
        let c = with_model(&initial, true);
        c.raw.execute_batch("INSERT INTO EARLY VALUES(1,17,1,7,100,NULL); INSERT INTO LATER VALUES(1,18,1,7,80,0)").unwrap();
        producer::manifest(&c.raw, "EVENTS", 1, false, &[1, 2]);
        let original = ingest(&c, 1);
        (c, original)
    };
    let (rejected, _) = start();
    rejected
        .raw
        .execute_batch("INSERT INTO EARLY VALUES(2,17,2,7,100,'EUR')")
        .unwrap();
    producer::manifest(&rejected.raw, "EVENTS", 2, true, &[1]);
    rejected.reject("DEAL_HISTORY", None);
    let (c, original) = start();
    let layout = || {
        rows(
            &c.dwh,
            "SELECT name,type,[notnull] FROM pragma_table_info('DEALS') ORDER BY cid",
        )
    };
    let before = layout();
    c.revise(&expanded);
    let revised = ingest(&c, 1);
    assert_eq!(
        revised.receipt.publication.generation,
        original.receipt.publication.generation
    );
    assert_eq!(layout(), before);
    c.raw
        .execute_batch("INSERT INTO LATEST VALUES(2,18,2,7,80,0,'EUR')")
        .unwrap();
    producer::manifest(&c.raw, "EVENTS", 2, false, &[3]);
    ingest(&c, 2);
    assert_eq!(layout(), before);
}

fn example(c: &Case, batch: u64) {
    c.raw
        .execute_batch(match batch {
            1 => "INSERT INTO EARLY VALUES(1,17,1,7,100)",
            2 => "INSERT INTO EARLY VALUES(2,17,2,7,110); INSERT INTO LATER VALUES(2,18,1,7,80,0)",
            3 => "INSERT INTO LATER VALUES(3,17,3,7,110,5)",
            _ => unreachable!(),
        })
        .unwrap();
    producer::manifest(&c.raw, "EVENTS", batch as i64, batch == 3, &[1, 2]);
}
const FIELDS: &str = "ID,VERSION,AMOUNT,DISCOUNT,CURRENCY";
fn ingest(c: &Case, batch: u64) -> Run {
    let accepted = c.run("DEAL_HISTORY", &[]);
    assert_eq!(accepted.position("EVENTS"), batch);
    let run = c.run("DEALS", &[]);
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
fn documented_amounts_membership_match_after_each_cut_and_one_run() {
    for together in [false, true] {
        let c = case();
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
                    "SELECT changed_VERSION,changed_AMOUNT,changed_DISCOUNT
                     FROM DEALS_CHANGES WHERE old_VERSION=1 AND new_VERSION=2"
                ),
                [vec![Integer(1), Integer(0), Integer(1)]]
            );
            assert_eq!(
                rows(&c.dwh, "SELECT changed_ALL_AMOUNT,changed_MODERN_AMOUNT FROM TOTALS_CHANGES WHERE old_MODERN_AMOUNT=80"),
                [vec![Integer(0), Integer(1)]]
            );
        }
    }
}

#[test]
fn mixed_branches_survive_a_physical_schema_change_without_logical_writes() {
    let c = case();
    c.raw
        .execute_batch(
            "INSERT INTO EARLY VALUES(1,17,1,7,100);
 INSERT INTO LATER VALUES(1,18,1,7,80,0);
 INSERT INTO LATEST VALUES(1,19,1,7,20,1,'EUR'),(1,20,1,7,50,2,'USD')",
        )
        .unwrap();
    producer::manifest(&c.raw, "EVENTS", 1, false, &[1, 2, 3]);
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
    c.raw.execute_batch("CREATE TABLE RENAMED(_batch_id INTEGER NOT NULL,id INTEGER NOT NULL,revision INTEGER NOT NULL,BUYER_ID INTEGER NOT NULL,PRICE REAL NOT NULL); INSERT INTO RENAMED VALUES(2,17,2,7,100);
 INSERT INTO LATER VALUES(2,18,2,7,80,0);
 INSERT INTO LATEST VALUES(2,19,2,7,20,1,'EUR'),(2,20,2,7,50,2,'USD')").unwrap();
    c.register_schema(
        "EVENTS",
        17,
        1,
        "RENAMED",
        Some(r#"{"id":"id","BUYER_ID":"BUYER_ID","AMOUNT":"PRICE"}"#),
    );
    producer::manifest(&c.raw, "EVENTS", 2, false, &[1, 2, 3]);
    let run = ingest(&c, 2);
    assert_eq!(run.receipt.counters.written, 0);
    reports(&c, Action::Incremental);
    assert_eq!(state(), before);
}

#[test]
fn a_new_format_and_breaking_cannot_skip_a_source_batch() {
    let c = case();
    example(&c, 1);
    ingest(&c, 1);
    let before = rows(&c.dwh, "SELECT * FROM DEAL_HISTORY");
    example(&c, 3);
    c.reject("DEAL_HISTORY", None);
    assert_eq!(rows(&c.dwh, "SELECT * FROM DEAL_HISTORY"), before);
}
#[test]
fn closed_version_set_survives_breaking_and_allows_downgrades() {
    let c = case();
    c.raw.execute_batch("INSERT INTO LATEST VALUES(1,17,1,7,100,0,'GBP'); INSERT INTO EARLY VALUES(2,17,2,7,100); INSERT INTO EARLY VALUES(3,17,3,7,100)").unwrap();
    for i in 1..=2 {
        producer::manifest(&c.raw, "EVENTS", i, false, &[1, 3]);
        ingest(&c, i as u64);
    }
    c.raw.execute_batch("CREATE TABLE UNKNOWN(_batch_id INTEGER NOT NULL,id INTEGER NOT NULL,revision INTEGER NOT NULL, BUYER_ID INTEGER NOT NULL, AMOUNT REAL NOT NULL); INSERT INTO UNKNOWN VALUES(3,18,1,7,80)").unwrap();
    c.register_schema("EVENTS", 21, 4, "UNKNOWN", None);
    producer::manifest(&c.raw, "EVENTS", 3, true, &[1, 4]);
    c.reject("DEAL_HISTORY", None);
    assert_eq!(
        rows(&c.dwh, "SELECT ID,VERSION FROM DEALS"),
        [vec![Integer(17), Integer(1)]]
    );
}

fn conditions(values: &str) -> Case {
    conditional_case(values, super::fact_impact::SOURCE)
}
fn conditional_case(values: &str, model: &str) -> Case {
    let c = Case::new(model);
    c.raw
        .execute_batch(&format!(
            "ALTER TABLE USERS ADD COLUMN MANAGER_ID INTEGER NOT NULL;
 ALTER TABLE USERS ADD COLUMN LEVEL INTEGER NOT NULL;
 ALTER TABLE USERS ADD COLUMN ZONE INTEGER NOT NULL;
 ALTER TABLE USERS ADD COLUMN PRICE INTEGER NOT NULL;
 ALTER TABLE USERS ADD COLUMN STATE TEXT;
 ALTER TABLE USERS ADD COLUMN DISCOUNT INTEGER;
 ALTER TABLE USERS ADD COLUMN NOTE TEXT;
 INSERT INTO USERS(_batch_id,ID,LEVEL,MANAGER_ID,ZONE,PRICE,STATE,DISCOUNT,NOTE) VALUES {values}"
        ))
        .unwrap();
    c
}

#[test]
fn every_update_must_satisfy_the_contract_even_if_superseded_or_breaking() {
    for broken in [false, true] {
        let c = conditions(
            "(1,1,1,1,7,5,'ok',NULL,NULL),(2,1,1,1,7,5,'ok',3,NULL),(2,1,2,1,7,5,'ok',2,NULL)",
        );
        c.publish("USERS", 1, false);
        c.draft("USERS", 2, broken);
        c.reject("USERS_HISTORY", None);
        assert_eq!(
            rows(&c.dwh, "SELECT revision FROM USERS_HISTORY"),
            [vec![Integer(1)]]
        );
    }
}

#[test]
fn optional_discount_inside_a_condition_is_forbidden_when_condition_is_null() {
    let c = conditions("(1,1,2,1,7,5,NULL,NULL,NULL),(2,1,2,1,7,5,NULL,0,NULL)");
    c.publish("USERS", 1, false);
    c.draft("USERS", 2, true);
    c.reject("USERS_HISTORY", None);
    assert_eq!(
        rows(&c.dwh, "SELECT DISCOUNT FROM USERS_HISTORY"),
        [vec![Null]]
    );
}

#[test]
fn conditional_fields_validate_required_and_forbidden_values_before_selecting_the_maximum() {
    let source = super::fact_impact::SOURCE
        .replace("\"discount\", tq.Integer | nil", "\"discount\", tq.Integer");
    for invalid in [
        "2,1,7,5,'ok',NULL,NULL",
        "1,1,7,5,'ok',NULL,'note'",
        "2,1,7,5,'off',0,NULL",
    ] {
        let c = conditional_case(
            &format!("(1,1,2,1,7,5,'ok',0,NULL),(2,1,{invalid}),(2,1,2,1,7,5,'ok',3,NULL)"),
            &source,
        );
        c.publish("USERS", 1, false);
        c.draft("USERS", 2, true);
        c.reject("USERS_HISTORY", None);
        assert_eq!(
            rows(&c.dwh, "SELECT revision,DISCOUNT FROM USERS_HISTORY"),
            [vec![Integer(1), Integer(0)]]
        );
    }
}

#[test]
fn revised_when_revalidates_both_entry_and_exit_on_superseded_rows() {
    for (first, after) in [("5", "gte(3)"), ("NULL", "gte(1)")] {
        let level = if first == "5" { 2 } else { 1 };
        let source = super::fact_impact::SOURCE
            .replace("\"discount\", tq.Integer | nil", "\"discount\", tq.Integer");
        let c = conditional_case(
            &format!("(1,1,{level},1,7,5,'ok',{first},NULL),(1,1,4,1,7,5,'ok',5,NULL)"),
            &source,
        );
        c.publish("USERS", 1, false);
        c.revise(&source.replace("gte(2)", after));
        c.reject("USERS_HISTORY", None);
        assert_eq!(
            rows(&c.dwh, "SELECT count(*) FROM USERS_HISTORY"),
            [vec![Integer(2)]]
        );
    }
}
