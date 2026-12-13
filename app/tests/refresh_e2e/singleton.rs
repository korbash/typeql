//! One possible key, independent of the presence or contents of its row.
use super::{example, rows, Action, Case, Integer, Null};
use typeql_protocol::refresh::SingleRow;

fn grand(options: &str) -> Case {
    let c = Case::new(&format!(
        r#"{}
local grand=tq.Unit:materialized_as{{
    database='dwh',table='GRAND',
    changes={{input={{database='raw',table='GRAND'}},{options}}}}}
grand.TOTAL=Paid.amount:sum()
grand.N=Paid:count()
dwh.GRAND=grand
"#,
        example::model()
    ));
    c.raw
        .execute_batch("CREATE TABLE GRAND(_batch_id,_seq,_op,TOTAL REAL,N INTEGER)")
        .unwrap();
    c
}

#[test]
fn all_null_is_a_row_and_repetitions_preserve_the_journal() {
    let c = grand("");
    c.raw
        .execute_batch("INSERT INTO GRAND VALUES (1,1,'update',NULL,NULL)")
        .unwrap();
    c.publish("GRAND", 1, "snapshot", false);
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
    c.raw
        .execute_batch(
            "INSERT INTO GRAND VALUES (2,1,'update',NULL,NULL),
            (3,1,'update',NULL,2),(3,2,'update',NULL,1),(4,1,'update',NULL,NULL)",
        )
        .unwrap();
    for (id, kind, breaking) in [
        (2, "snapshot", false),
        (3, "delta", true),
        (4, "delta", true),
        (5, "delta", false),
    ] {
        c.publish("GRAND", id, kind, breaking);
    }
    let run = c.run("GRAND", &[]);
    assert_eq!(run.position("GRAND"), 5);
    assert_eq!(run.receipt.counters.operations, 4);
    assert_eq!(run.receipt.counters.written, 0);
    assert_eq!(state(), before);
    assert_eq!(journal(), initial);
    assert_eq!(c.run("GRAND", &[]).plan.action, Action::Verify);

    c.raw
        .execute_batch("INSERT INTO GRAND VALUES (6,1,'update',NULL,1),(6,2,'update',NULL,NULL)")
        .unwrap();
    c.publish("GRAND", 6, "delta", false);
    let error = c.reject("GRAND", None);
    assert!(error.contains("immutable N"), "{error}");
    assert_eq!(state(), before);
    assert_eq!(journal(), initial);
}

#[test]
fn mandatory_singleton_rejects_empty_or_duplicate_snapshots() {
    for values in [
        "",
        "INSERT INTO GRAND VALUES (1,1,'update',NULL,NULL),(1,2,'update',NULL,NULL)",
    ] {
        let c = grand("allow_delete=true");
        c.raw.execute_batch(values).unwrap();
        c.publish("GRAND", 1, "snapshot", true);
        let error = c.reject("GRAND", None);
        assert!(
            error.contains("exactly one Unit row") || error.contains("duplicate key"),
            "{error}"
        );
        assert!(rows(&c.dwh, "SELECT name FROM sqlite_schema WHERE name='GRAND'").is_empty());
    }
}

#[test]
fn every_delivery_must_leave_the_unit_present() {
    let c = grand("allow_delete=true");
    c.raw
        .execute_batch(
            "INSERT INTO GRAND VALUES (1,1,'update',NULL,NULL),
            (2,1,'delete',NULL,NULL),(2,2,'update',NULL,2),
            (3,1,'delete',NULL,NULL),(4,1,'update',NULL,3)",
        )
        .unwrap();
    c.publish("GRAND", 1, "snapshot", false);
    c.run("GRAND", &[]);
    c.publish("GRAND", 2, "delta", false);
    let result = c.run("GRAND", &[]);
    assert_eq!(result.receipt.counters.updated, 1);
    c.publish("GRAND", 3, "delta", true);
    c.publish("GRAND", 4, "delta", false);
    let error = c.reject("GRAND", None);
    assert!(error.contains("exactly one Unit row"), "{error}");
    assert_eq!(rows(&c.dwh, "SELECT N FROM GRAND"), [vec![Integer(2)]]);
    assert_eq!(
        rows(&c.dwh, "SELECT version FROM GRAND_CHANGES ORDER BY version"),
        [vec![Integer(1)], vec![Integer(2)]]
    );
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
    database="dwh",table="MAYBE",
    changes={input={database="raw",table="MAYBE"},allow_delete=true}}
t.N=Maybe.n
dwh.MAYBE=t
"#;

#[test]
fn empty_subset_can_gain_and_lose_an_all_null_row() {
    let c = Case::new(SUBSET);
    c.raw
        .execute_batch(
            "CREATE TABLE MAYBE(_batch_id,_seq,_op,N INTEGER);
        INSERT INTO MAYBE VALUES (2,1,'update',NULL),(3,1,'delete',NULL)",
        )
        .unwrap();
    c.publish("MAYBE", 1, "snapshot", false);
    let initial = c.run("MAYBE", &[]);
    assert_eq!(
        initial.plan.definition.single_row,
        Some(SingleRow::Optional)
    );
    assert_eq!(initial.receipt.counters.rows_after, 0);
    c.publish("MAYBE", 2, "delta", false);
    assert_eq!(c.run("MAYBE", &[]).receipt.counters.inserted, 1);
    assert_eq!(rows(&c.dwh, "SELECT N FROM MAYBE"), [vec![Null]]);
    c.publish("MAYBE", 3, "delta", false);
    assert_eq!(c.run("MAYBE", &[]).receipt.counters.deleted, 1);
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

#[test]
fn row_key_checks_apply_the_same_presence_rule_as_ingestion() {
    use std::{path::Path, process::Command};
    for (c, table, columns, required) in [
        (grand(""), "GRAND", "TOTAL REAL,N INTEGER", true),
        (Case::new(SUBSET), "MAYBE", "N INTEGER", false),
    ] {
        let dir = Path::new(c.dwh.path().unwrap()).parent().unwrap();
        let id = format!("row_key:dwh.{table}");
        let output = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
            .current_dir(dir)
            .args(["data-tests", &id])
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_EXPLORER_AUTOSTART", "0")
            .env("TYPEQL_EDITOR_BRIDGE", "0")
            .env_remove("TYPEQL_ROOT")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let tests: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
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
