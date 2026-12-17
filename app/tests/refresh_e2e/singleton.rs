//! One possible fact, independent of the chosen physical key.
use super::{example, rows, Case, Deal, Integer, Null};
use typeql_protocol::refresh::SingleRow;

fn grand() -> Case {
    grand_with_key("")
}

fn grand_with_key(key: &str) -> Case {
    let count = if key.is_empty() {
        "Paid:count()"
    } else {
        "Paid:count():coalesce(0)"
    };
    Case::new(&format!(
        r#"{}
local grand=tq.Unit:materialized_as{{
    database='dwh',table='GRAND',{key}
    refresh={{mode="incremental"}}}}
grand.TOTAL=Paid.amount:sum()
grand.N={count}
dwh.GRAND=grand
"#,
        example::model()
    ))
}

#[test]
fn all_null_is_a_row_and_repetitions_preserve_the_journal() {
    let c = grand();
    c.users(7..=7);
    c.ingest(1, false, &[]);
    let definition = c.preview("GRAND").definition;
    assert_eq!(definition.single_row, Some(SingleRow::Required));
    assert!(definition.key.is_empty());
    let first = c.run("GRAND", &[]);
    assert_eq!(first.receipt.counters.inserted, 1);
    let state = || rows(&c.dwh, "SELECT TOTAL,N,updated_at FROM GRAND");
    let before = state();
    assert_eq!(before.len(), 1);
    assert_eq!(&before[0][..2], &[Null, Null]);
    let journal = || {
        rows(&c.dwh, "SELECT was_present,is_present,old_N,new_N,changed_TOTAL,changed_N FROM GRAND_CHANGES ORDER BY version")
    };
    let initial = journal();
    assert_eq!(
        initial,
        [vec![
            Integer(0),
            Integer(1),
            Null,
            Null,
            Integer(1),
            Integer(1)
        ]]
    );
    c.ingest(2, false, &[]);
    c.ingest(
        3,
        true,
        &[Deal(1, 7, None, "paid"), Deal(2, 7, None, "paid")],
    );
    c.delete("DEALS", 4, 1);
    c.delete("DEALS", 4, 2);
    c.ingest(4, true, &[]);
    c.ingest(5, false, &[]);
    let run = c.run("GRAND", &[]);
    assert_eq!(run.receipt.counters.written, 0);
    assert_eq!(state(), before);
    assert_eq!(journal(), initial);
}
const SUBSET: &str = r#"
local shop=tq.namespace("shop")
local dwh=tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)
shop.Maybe=tq.dimension(tq.Unit)
local Maybe=shop.Maybe
Maybe:declare("n",tq.Integer | nil)
local t=Maybe:materialized_as{
 database="dwh",table="INPUT"}
t.N=Maybe.n
dwh.INPUT=t
local copy=Maybe:materialized_as{database="dwh",table="MAYBE",refresh={mode="full"}}
copy.N=Maybe.n
dwh.MAYBE=copy
"#;

#[test]
fn empty_subset_can_gain_and_lose_an_all_null_row() {
    let c = Case::new(SUBSET);
    c.dwh
        .execute_batch("CREATE TABLE INPUT(N INTEGER)")
        .unwrap();
    let initial = c.run("MAYBE", &["--full"]);
    assert_eq!(
        initial.plan.definition.single_row,
        Some(SingleRow::Optional)
    );
    assert_eq!(initial.receipt.counters.rows_after, 0);
    c.dwh
        .execute_batch("INSERT INTO INPUT VALUES(NULL)")
        .unwrap();
    assert_eq!(c.run("MAYBE", &["--full"]).receipt.counters.inserted, 1);
    assert_eq!(rows(&c.dwh, "SELECT N FROM MAYBE"), [vec![Null]]);
    c.dwh.execute_batch("DELETE FROM INPUT").unwrap();
    assert_eq!(c.run("MAYBE", &["--full"]).receipt.counters.deleted, 1);
    assert!(rows(&c.dwh, "SELECT N FROM MAYBE").is_empty());
    assert_eq!(
        rows(
            &c.dwh,
            "SELECT was_present,is_present,changed_N FROM MAYBE_CHANGES ORDER BY version"
        ),
        [
            vec![Integer(0), Integer(1), Integer(1)],
            vec![Integer(1), Integer(0), Integer(1)]
        ]
    );
}

pub(super) fn data_checks(c: &Case, filter: &str) -> serde_json::Value {
    use std::{path::Path, process::Command};
    let dir = Path::new(c.dwh.path().unwrap()).parent().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
        .current_dir(dir)
        .args(["data-tests", filter])
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .env("TYPEQL_EXPLORER_AUTOSTART", "0")
        .env("TYPEQL_EDITOR_BRIDGE", "0")
        .env_remove("TYPEQL_ROOT")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn row_key_checks_apply_the_same_presence_rule_as_refresh() {
    for (c, table, columns, required) in [
        (grand(), "GRAND", "TOTAL REAL,N INTEGER", true),
        (Case::new(SUBSET), "MAYBE", "N INTEGER", false),
    ] {
        let tests = data_checks(&c, &format!("row_key:dwh.{table}"));
        let sql = tests[0]["sql"]
            .as_str()
            .unwrap_or_else(|| panic!("{tests}"));
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(&format!(
            "ATTACH ':memory:' AS dwh; CREATE TABLE dwh.{table}({columns})"
        ))
        .unwrap();
        assert_eq!(!rows(&db, sql).is_empty(), required);
        let insert = format!("INSERT INTO dwh.{table} DEFAULT VALUES");
        db.execute(&insert, []).unwrap();
        assert!(rows(&db, sql).is_empty());
        db.execute(&insert, []).unwrap();
        assert_eq!(rows(&db, sql), [vec![Integer(2)]]);
    }
}

#[test]
fn explicit_key_preserves_cardinality_and_allows_key_replacement() {
    for (key, expected) in [("key={},", vec![]), ("key={'N'},", vec!["N"])] {
        let c = grand_with_key(key);
        c.users(7..=7);
        c.ingest(1, false, &[Deal(1, 7, None, "paid")]);
        let first = c.run("GRAND", &[]);
        assert_eq!(first.plan.definition.single_row, Some(SingleRow::Required));
        assert_eq!(first.plan.definition.key, expected);
        c.ingest(2, true, &[Deal(2, 7, None, "paid")]);
        let next = c.run("GRAND", &[]);
        let counts = next.receipt.counters;
        assert_eq!((counts.rows_before, counts.rows_after), (1, 1));
        assert_eq!(
            (counts.deleted, counts.inserted, counts.updated),
            if expected.is_empty() {
                (0, 0, 1)
            } else {
                (1, 1, 0)
            }
        );
        assert_eq!(rows(&c.dwh, "SELECT N FROM GRAND"), [vec![Integer(2)]]);
        if !expected.is_empty() {
            assert_eq!(rows(&c.dwh, "SELECT key_N,was_present,is_present FROM GRAND_CHANGES WHERE version=2 ORDER BY key_N"),
                [vec![Integer(1),Integer(1),Integer(0)],vec![Integer(2),Integer(0),Integer(1)]]);
        }
    }
}

#[test]
fn distinct_explicit_keys_cannot_create_extra_unit_facts() {
    let c = grand_with_key("key={'N'},");
    let tests = data_checks(&c, "dwh.GRAND");
    let check = |name: &str| {
        tests
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["check"] == name)
            .unwrap_or_else(|| panic!("missing {name}: {tests}"))
    };
    let size = check("unit_cardinality");
    let unique = check("row_key");
    assert_ne!(size["fingerprint"], unique["fingerprint"]);
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("ATTACH ':memory:' AS dwh; CREATE TABLE dwh.GRAND(TOTAL REAL,N INTEGER)")
        .unwrap();
    let violations = |test: &serde_json::Value| rows(&db, test["sql"].as_str().unwrap());
    assert_eq!(violations(size), [vec![Integer(0)]]);
    db.execute_batch("INSERT INTO dwh.GRAND(N) VALUES(1),(2)")
        .unwrap();
    assert_eq!(violations(size), [vec![Integer(2)]]);
    assert!(violations(unique).is_empty());
}
