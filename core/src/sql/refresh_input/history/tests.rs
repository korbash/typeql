use super::super::tests::{batch, column, contract, query, scalar};
use super::*;
use rusqlite::Connection;

fn jobs(packet: Batch, dialect: &str) -> Result<Vec<Job>> {
    let rules = contract();
    let columns = [
        column("TENANT", P::Text, false),
        column("ID", P::Int, false),
        column("R", P::Int, false),
        column("V", P::Int, true),
        column("G", P::Text, false),
        column("B", P::Int, false),
        column("AMOUNT", P::Decimal, true),
        column("FEE", P::Decimal, true),
    ];
    let schema = Schema::new(
        &rules,
        &columns,
        &["TENANT".into(), "ID".into(), "R".into()],
        false,
        dialect,
    )?;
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
        key: vec!["TENANT".into(), "ID".into()],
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
    relation::with_interning(|| History::new(&schema, &layout)?.ingest(&packet, "gen"))
}

fn run(old: &str, raw: &str, kind: BatchKind) -> std::result::Result<Connection, String> {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TEMP TABLE _tq_old(TENANT,ID,R,V,G,B,AMOUNT,FEE);
         CREATE TEMP TABLE _tq_delivery_2(_batch_id,TENANT,ID,R,V,G,B,AMOUNT,FEE);",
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
        ..batch(kind, rows)
    };
    query(&db, &jobs(packet, "sqlite").unwrap())?;
    Ok(db)
}

const OLD: &str = "('A',1,5,1,'origin',1,100,NULL), ('A',1,7,NULL,'gen',1,NULL,NULL)";

#[test]
fn old_observations_and_tombstones_are_appended_without_reassigning_first_batch() {
    let db = run(
        OLD,
        "
        (2,'A',1,5,1,'gen',2,100,NULL),
        (2,'A',1,6,2,'gen',2,150,0),
        (2,'A',1,7,NULL,'gen',2,NULL,NULL),
        (2,'A',1,8,1,'gen',2,100,NULL),
        (2,'B',1,5,NULL,'gen',2,NULL,NULL),
        (2,'A',1,6,2,'gen',2,150,0)",
        BatchKind::Delta,
    )
    .unwrap();
    assert_eq!(scalar(&db, "SELECT count(*) FROM patch"), 3);
    assert_eq!(scalar(&db, "SELECT count(*) FROM patch WHERE was_present OR NOT is_present OR NOT changed_FEE OR NOT write_FEE OR new_B <> 2"), 0);
    db.execute_batch("INSERT INTO _tq_old SELECT new_TENANT,new_ID,new_R,new_V,new_G,new_B,new_AMOUNT,new_FEE FROM patch").unwrap();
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
    for (old, value, reason) in [
        (
            OLD,
            "(2,'A',1,5,1,'gen',2,101,NULL)",
            "revision conflict for AMOUNT",
        ),
        (
            OLD,
            "(2,'A',1,5,1,'gen',2,100.0,NULL)",
            "revision conflict for AMOUNT",
        ),
        (
            OLD,
            "(2,'A',1,5,2,'gen',2,100,NULL)",
            "revision conflict for V",
        ),
        (
            "",
            "(2,'A',1,5,1,'gen',2,1.0,NULL),(2,'A',1,5,1,'gen',2,1,NULL)",
            "revision conflict for AMOUNT",
        ),
        (
            "",
            "(2,'A',1,5,2,'gen',2,NULL,0),(2,'A',1,5,2,'gen',2,NULL,NULL)",
            "revision conflict for FEE",
        ),
        (
            "",
            "(2,'A',1,5,2,'gen',2,NULL,NULL),(2,'A',1,5,NULL,'gen',2,NULL,NULL)",
            "revision conflict for V",
        ),
        (
            "('A',1,5,1,NULL,1,100,NULL)",
            "(2,'A',1,5,1,'gen',2,100,NULL)",
            "missing first batch evidence",
        ),
        (
            "('A',1,5,1,'gen',3,100,NULL)",
            "(2,'A',1,5,1,'gen',2,100,NULL)",
            "missing first batch evidence",
        ),
        (
            "",
            "(2,'A',1,5,NULL,'gen',2,0,NULL)",
            "unexpected payload for AMOUNT",
        ),
        (
            "",
            "(2,'A',1,5,1,'gen',2,1,0)",
            "unexpected payload for FEE",
        ),
        ("", "(2,'A',1,5,1,'gen',2,NULL,NULL)", "missing AMOUNT"),
        (
            "",
            "(2,'A',1,5,0,'gen',2,NULL,NULL)",
            "unknown version for V",
        ),
        (
            "",
            "(2,'A',1,5,3,'gen',2,NULL,NULL)",
            "unknown version for V",
        ),
        (
            "",
            "(2,'A',1,5,1,'gen',2,'1',NULL)",
            "invalid type for AMOUNT",
        ),
        ("", "(2,'A',1,NULL,1,'gen',2,1,NULL)", "missing R"),
        ("", "(2,NULL,1,5,1,'gen',2,1,NULL)", "missing TENANT"),
        (
            "",
            "(2,'A',1,5,1,'gen',1,1,NULL)",
            "wrong first batch for incoming state",
        ),
        (
            "",
            "(2,'A',1,5,1,'wrong',2,1,NULL)",
            "wrong first batch for incoming state",
        ),
        ("", "(1,'A',1,5,1,'gen',2,1,NULL)", "invalid _batch_id"),
    ] {
        let raw = format!("{value},(2,'A',1,10,1,'gen',2,42,NULL)");
        assert_eq!(
            run(old, &raw, BatchKind::Delta).unwrap_err(),
            reason,
            "{value}"
        );
    }
}

#[test]
fn snapshot_is_a_certificate_of_tips_and_never_implicitly_deletes() {
    for (raw, expected) in [
        ("", "snapshot omits known key"),
        ("(2,'B',1,8,1,'gen',2,1,NULL)", "snapshot omits known key"),
        (
            "(2,'A',1,6,1,'gen',2,1,NULL)",
            "snapshot revision regressed",
        ),
        (
            "(2,'A',1,8,2,'gen',2,1,NULL),(2,'A',1,9,1,'gen',2,2,NULL)",
            "duplicate snapshot key",
        ),
        (
            "(2,'A',1,8,2,'gen',2,1,NULL),(2,'A',1,8,2,'gen',2,1,NULL)",
            "duplicate snapshot key",
        ),
    ] {
        assert_eq!(run(OLD, raw, BatchKind::Snapshot).unwrap_err(), expected);
    }
    for (old, raw, kind) in [
        ("", "", BatchKind::Snapshot),
        (OLD, "", BatchKind::Delta),
        (
            OLD,
            "(2,'A',1,7,NULL,'gen',2,NULL,NULL)",
            BatchKind::Snapshot,
        ),
    ] {
        let db = run(old, raw, kind).unwrap();
        assert_eq!(scalar(&db, "SELECT count(*) FROM patch"), 0);
    }
}

#[test]
fn history_sql_has_no_operations_or_synthetic_order_and_requires_first_snapshot() {
    for dialect in ["sqlite", "snowflake"] {
        let initial = Batch {
            batch_id: 1,
            ..batch(BatchKind::Delta, 0)
        };
        assert!(jobs(initial, dialect).is_err());
        let snapshot = Batch {
            batch_id: 1,
            ..batch(BatchKind::Snapshot, 0)
        };
        for job in jobs(snapshot, dialect).unwrap() {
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
