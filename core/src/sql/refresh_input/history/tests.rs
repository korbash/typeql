use super::super::tests::{batch, column, contract, query, scalar};
use super::*;
use rusqlite::Connection;
use std::collections::BTreeMap;

fn jobs(packet: Batch, dialect: &str) -> Result<Vec<Job>> {
    let rules = contract();
    let columns = [
        column("ID", P::Text, false),
        column("R", P::Int, false),
        column("V", P::Int, true),
        column("G", P::Text, false),
        column("B", P::Int, false),
        column("AMOUNT", P::Decimal, true),
        column("FEE", P::Decimal, true),
    ];
    let schema = Schema::new(&rules, &columns, &["ID".into(), "R".into()], dialect)?;
    let layout = HistoryContract {
        identity: "family".into(),
        branch_formulas: BTreeMap::from([
            (0, BTreeMap::new()),
            (1, BTreeMap::from([("AMOUNT".into(), "amount".into())])),
            (
                2,
                BTreeMap::from([
                    ("AMOUNT".into(), "amount".into()),
                    ("FEE".into(), "fee".into()),
                ]),
            ),
        ]),
        key: "ID".into(),
        revision: "R".into(),
        version: "V".into(),
        generation: "G".into(),
        batch_id: "B".into(),
        branches: BTreeMap::from([
            (0, BTreeMap::new()),
            (1, BTreeMap::from([("AMOUNT".into(), false)])),
            (
                2,
                BTreeMap::from([("AMOUNT".into(), true), ("FEE".into(), true)]),
            ),
        ]),
    };
    relation::with_interning(|| {
        History::new(&schema, &layout)?.ingest(
            &packet,
            "gen",
            &Address {
                database: "temp".into(),
                table: "_tq_old".into(),
            },
        )
    })
}

fn run(old: &str, raw: &str) -> std::result::Result<Connection, String> {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TEMP TABLE _tq_old(ID,R,V,G,B,AMOUNT,FEE);
         CREATE TEMP VIEW _tq_old__typeql_keys AS SELECT * FROM (SELECT *,ROW_NUMBER() OVER(PARTITION BY ID ORDER BY R DESC) AS n FROM _tq_old) WHERE n=1;
         CREATE TEMP TABLE _tq_delivery_2(_batch_id,ID,R,V,G,B,AMOUNT,FEE);",
    )
    .unwrap();
    if !old.is_empty() {
        db.execute_batch(&format!("INSERT INTO _tq_old VALUES {old}"))
            .unwrap();
    }
    if !raw.is_empty() {
        db.execute_batch(&format!("INSERT INTO _tq_delivery_2 VALUES {raw}"))
            .unwrap();
    }
    let rows = scalar(&db, "SELECT COUNT(*) FROM _tq_delivery_2") as u64;
    let packet = Batch {
        breaking: true,
        ..batch(rows)
    };
    query(&db, &jobs(packet, "sqlite").unwrap())?;
    Ok(db)
}

const OLD: &str = "('A',5,1,'origin',1,100,NULL), ('A',7,NULL,'gen',1,NULL,NULL)";

#[test]
fn late_revisions_and_tombstones_are_each_appended_once() {
    let db = run(
        OLD,
        "
        (2,'A',6,2,'gen',2,150,0),
        (2,'A',8,1,'gen',2,100,NULL),
        (2,'B',5,NULL,'gen',2,NULL,NULL)",
    )
    .unwrap();
    assert_eq!(scalar(&db, "SELECT count(*) FROM patch"), 3);
    assert_eq!(scalar(&db, "SELECT count(*) FROM patch WHERE was_present OR NOT is_present OR NOT changed_FEE OR NOT write_FEE OR new_B <> 2"), 0);
    db.execute_batch(
        "INSERT INTO _tq_old SELECT new_ID,new_R,new_V,new_G,new_B,new_AMOUNT,new_FEE FROM patch",
    )
    .unwrap();
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) FROM _tq_old WHERE G='origin' AND B=1 AND R=5"
        ),
        1
    );
    assert_eq!(
        scalar(&db, "SELECT count(*) FROM _tq_old WHERE V IS NULL"),
        2
    );
    assert_eq!(scalar(&db, "SELECT FEE FROM _tq_old WHERE R=6"), 0);
    assert_eq!(scalar(&db, "SELECT count(*) FROM _tq_old"), 5);
}

#[test]
fn contradictions_even_on_losing_rows_cannot_be_authorized_by_breaking() {
    for (old, value, repeated) in [
        (OLD, "(2,'A',5,1,'gen',2,101,NULL)", true),
        (OLD, "(2,'A',5,1,'gen',2,100.0,NULL)", true),
        (OLD, "(2,'A',5,2,'gen',2,100,NULL)", true),
        (
            "",
            "(2,'A',5,1,'gen',2,1.0,NULL),(2,'A',5,1,'gen',2,1,NULL)",
            true,
        ),
        (
            "",
            "(2,'A',5,2,'gen',2,NULL,0),(2,'A',5,2,'gen',2,NULL,NULL)",
            true,
        ),
        (
            "",
            "(2,'A',5,2,'gen',2,NULL,NULL),(2,'A',5,NULL,'gen',2,NULL,NULL)",
            true,
        ),
        (
            "('A',5,1,NULL,1,100,NULL)",
            "(2,'A',5,1,'gen',2,100,NULL)",
            true,
        ),
        (
            "('A',5,1,'gen',3,100,NULL)",
            "(2,'A',5,1,'gen',2,100,NULL)",
            true,
        ),
        ("", "(2,'A',5,NULL,'gen',2,0,NULL)", false),
        ("", "(2,'A',5,1,'gen',2,1,0)", false),
        ("", "(2,'A',5,1,'gen',2,NULL,NULL)", false),
        ("", "(2,'A',5,0,'gen',2,NULL,NULL)", false),
        ("", "(2,'A',5,3,'gen',2,NULL,NULL)", false),
        ("", "(2,'A',5,1,'gen',2,'1',NULL)", false),
        ("", "(2,'A',NULL,1,'gen',2,1,NULL)", false),
        ("", "(2,NULL,5,1,'gen',2,1,NULL)", false),
        ("", "(2,'A',5,1,'gen',1,1,NULL)", false),
        ("", "(2,'A',5,1,'wrong',2,1,NULL)", false),
        ("", "(1,'A',5,1,'gen',2,1,NULL)", false),
    ] {
        let raw = format!("{value},(2,'A',10,1,'gen',2,42,NULL)");
        assert_eq!(run(old, &raw).unwrap_err() == "pair", repeated, "{value}");
    }
}

#[test]
fn first_delta_has_no_operations_or_synthetic_order() {
    for dialect in ["sqlite", "snowflake"] {
        let initial = Batch {
            batch_id: 1,
            ..batch(0)
        };
        for job in jobs(initial, dialect).unwrap() {
            for forbidden in [
                "_seq",
                "_op",
                "ingested_at",
                "ROW_NUMBER",
                "SELECT DISTINCT",
            ] {
                assert!(!job.sql.contains(forbidden), "{}", job.sql);
            }
            if dialect == "snowflake" {
                assert!(!job.sql.contains("TYPEOF("));
            }
        }
    }
}
