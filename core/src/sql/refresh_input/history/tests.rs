use super::super::tests::{batch, column, contract, query, scalar};
use super::*;
use rusqlite::Connection;
use std::collections::BTreeMap;

fn jobs(packet: Batch, dialect: &str) -> Result<Vec<Job>> {
    jobs_with_key(packet, dialect, &[column("id", P::Text, false)])
}

fn jobs_with_key(packet: Batch, dialect: &str, key: &[Column]) -> Result<Vec<Job>> {
    let rules = contract();
    // The physical layout need not follow the identity layout.
    let mut columns = key.iter().rev().cloned().collect::<Vec<_>>();
    columns.extend([
        column("revision", P::Int, false),
        column("V", P::Int, true),
        column("G", P::Text, false),
        column("B", P::Int, false),
        column("AMOUNT", P::Decimal, true),
        column("FEE", P::Decimal, true),
    ]);
    let layout = HistoryContract {
        family: false,
        targets: Vec::new(),
        identity: "family".into(),
        branch_formulas: BTreeMap::from([
            (DELETED, BTreeMap::new()),
            (1, BTreeMap::from([("AMOUNT".into(), "amount".into())])),
            (
                2,
                BTreeMap::from([
                    ("AMOUNT".into(), "amount".into()),
                    ("FEE".into(), "fee".into()),
                ]),
            ),
        ]),
        key: key.iter().map(|f| f.name.clone()).collect(),
        revision: "revision".into(),
        version: "V".into(),
        generation: "G".into(),
        batch_id: "B".into(),
        branches: BTreeMap::from([
            (DELETED, BTreeMap::new()),
            (1, BTreeMap::from([("AMOUNT".into(), false)])),
            (
                2,
                BTreeMap::from([("AMOUNT".into(), true), ("FEE".into(), true)]),
            ),
        ]),
        decoding: "formats".into(),
    };
    let mut state = layout.key.clone();
    state.push(layout.revision.clone());
    let schema = Schema::new(&rules, &columns, &state, dialect)?;
    relation::with_interning(|| {
        History::new(&schema, &layout)?.accept(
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
        "CREATE TEMP TABLE _tq_old(id,revision,V,G,B,AMOUNT,FEE);
         CREATE TEMP TABLE _tq_delivery_2(_batch_id,_tq_problem,_tq_label,id,revision,V,G,B,AMOUNT,FEE);",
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
        (2,NULL,1,'A',6,2,'gen',2,150,0),
        (2,NULL,1,'A',8,1,'gen',2,100,NULL),
        (2,NULL,1,'B',5,NULL,'gen',2,NULL,NULL)",
    )
    .unwrap();
    assert_eq!(scalar(&db, "SELECT count(*) FROM patch"), 3);
    assert_eq!(scalar(&db, "SELECT count(*) FROM patch WHERE was_present OR NOT is_present OR NOT changed_FEE OR NOT write_FEE OR new_B <> 2"), 0);
    db.execute_batch(
        "INSERT INTO _tq_old SELECT new_id,new_revision,new_V,new_G,new_B,new_AMOUNT,new_FEE FROM patch",
    )
    .unwrap();
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) FROM _tq_old WHERE G='origin' AND B=1 AND revision=5"
        ),
        1
    );
    assert_eq!(
        scalar(&db, "SELECT count(*) FROM _tq_old WHERE V IS NULL"),
        2
    );
    assert_eq!(scalar(&db, "SELECT FEE FROM _tq_old WHERE revision=6"), 0);
    assert_eq!(scalar(&db, "SELECT count(*) FROM _tq_old"), 5);
}

#[test]
fn contradictions_even_on_losing_rows_cannot_be_authorized_by_breaking() {
    for (old, value, repeated) in [
        (OLD, "(2,NULL,1,'A',5,1,'gen',2,101,NULL)", true),
        (OLD, "(2,NULL,1,'A',5,1,'gen',2,100.0,NULL)", true),
        (OLD, "(2,NULL,1,'A',5,2,'gen',2,100,NULL)", true),
        (
            "",
            "(2,NULL,1,'A',5,1,'gen',2,1.0,NULL),(2,NULL,1,'A',5,1,'gen',2,1,NULL)",
            true,
        ),
        (
            "",
            "(2,NULL,1,'A',5,2,'gen',2,NULL,0),(2,NULL,1,'A',5,2,'gen',2,NULL,NULL)",
            true,
        ),
        (
            "",
            "(2,NULL,1,'A',5,2,'gen',2,NULL,NULL),(2,NULL,1,'A',5,NULL,'gen',2,NULL,NULL)",
            true,
        ),
        (
            "('A',5,1,NULL,1,100,NULL)",
            "(2,NULL,1,'A',5,1,'gen',2,100,NULL)",
            true,
        ),
        (
            "('A',5,1,'gen',3,100,NULL)",
            "(2,NULL,1,'A',5,1,'gen',2,100,NULL)",
            true,
        ),
        ("", "(2,NULL,1,'A',5,NULL,'gen',2,0,NULL)", false),
        ("", "(2,NULL,1,'A',5,1,'gen',2,1,0)", false),
        ("", "(2,NULL,1,'A',5,1,'gen',2,NULL,NULL)", false),
        ("", "(2,NULL,1,'A',5,0,'gen',2,NULL,NULL)", false),
        ("", "(2,NULL,1,'A',5,3,'gen',2,NULL,NULL)", false),
        ("", "(2,NULL,1,'A',5,1,'gen',2,'1',NULL)", false),
        ("", "(2,NULL,1,'A',NULL,1,'gen',2,1,NULL)", false),
        ("", "(2,NULL,1,NULL,5,1,'gen',2,1,NULL)", false),
        ("", "(2,NULL,1,'A',5,1,'gen',1,1,NULL)", false),
        ("", "(2,NULL,1,'A',5,1,'wrong',2,1,NULL)", false),
        ("", "(1,NULL,1,'A',5,1,'gen',2,1,NULL)", false),
        ("", "(2,'params.amount',1,'A',5,NULL,'gen',2,NULL,NULL)", false),
    ] {
        let raw = format!("{value},(2,NULL,1,'A',10,1,'gen',2,42,NULL)");
        assert_eq!(run(old, &raw).unwrap_err() == "pair", repeated, "{value}");
    }
}

#[test]
fn tuple_collisions_require_every_typed_component_and_the_revision() -> Result<()> {
    // These physical names would shadow new_batch and new_version if
    // diagnostics were derived from the column names.
    let key = [
        column("version", P::Text, false),
        column("batch", P::Int, false),
    ];
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TEMP TABLE _tq_old(batch,version,revision,V,G,B,AMOUNT,FEE);
         CREATE TEMP TABLE _tq_delivery_2(_batch_id,_tq_problem,_tq_label,batch,version,revision,V,G,B,AMOUNT,FEE);
         INSERT INTO _tq_old VALUES (4,'s',1,1,'origin',1,42,NULL);
         INSERT INTO _tq_delivery_2 VALUES
            (2,NULL,1,5,'s',1,1,'gen',2,1,NULL),
            (2,NULL,1,4,'t',1,1,'gen',2,2,NULL),
            (2,NULL,1,4,'s',2,NULL,'gen',2,NULL,NULL);",
    )
    .unwrap();
    jobs_with_key(batch(3), "snowflake", &key)?;
    let jobs = jobs_with_key(batch(3), "sqlite", &key)?;
    query(&db, &jobs).unwrap();
    assert_eq!(scalar(&db, "SELECT COUNT(*) FROM patch"), 3);
    let conflict = |scope| {
        let job = jobs
            .iter()
            .find(|job| job.role == JobRole::PairCheck(scope))
            .unwrap();
        db.query_row(&job.sql, [], |row| {
            Ok((
                row.get::<_, String>("key_0")?,
                row.get::<_, i64>("key_1")?,
                row.get::<_, i64>("new_revision")?,
                row.get::<_, i64>("old_batch")?,
                row.get::<_, i64>("new_batch")?,
                row.get::<_, i64>("old_version")?,
                row.get::<_, i64>("new_version")?,
            ))
        })
        .unwrap()
    };
    db.execute_batch("UPDATE _tq_delivery_2 SET revision=1 WHERE V IS NULL")
        .unwrap();
    assert_eq!(query(&db, &jobs).unwrap_err(), "pair");
    assert_eq!(conflict(PairScope::Archive), ("s".into(), 4, 1, 1, 2, 1, DELETED));
    db.execute_batch("UPDATE _tq_delivery_2 SET batch=5 WHERE V IS NULL")
        .unwrap();
    assert_eq!(query(&db, &jobs).unwrap_err(), "pair");
    assert_eq!(
        conflict(PairScope::Delivery),
        ("s".into(), 5, 1, 2, 2, DELETED, 1)
    );
    for (update, expected) in [
        ("batch=NULL", "missing batch"),
        ("version=NULL", "missing version"),
        ("batch='5'", "invalid type for batch"),
        ("version=1", "invalid type for version"),
    ] {
        db.execute_batch(&format!(
            "SAVEPOINT item; UPDATE _tq_delivery_2 SET {update} WHERE V IS NULL"
        ))
        .unwrap();
        assert_eq!(query(&db, &jobs).unwrap_err(), expected);
        db.execute_batch("ROLLBACK TO item; RELEASE item").unwrap();
    }
    Ok(())
}

#[test]
fn unit_states_conflict_by_revision_alone() -> Result<()> {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TEMP TABLE _tq_old(revision,V,G,B,AMOUNT,FEE);
         CREATE TEMP TABLE _tq_delivery_2(_batch_id,_tq_problem,_tq_label,revision,V,G,B,AMOUNT,FEE);
         INSERT INTO _tq_old VALUES (1,1,'origin',1,42,NULL);
         INSERT INTO _tq_delivery_2 VALUES
            (2,NULL,1,2,1,'gen',2,1,NULL),
            (2,NULL,1,3,NULL,'gen',2,NULL,NULL);",
    )
    .unwrap();
    jobs_with_key(batch(2), "snowflake", &[])?;
    let jobs = jobs_with_key(batch(2), "sqlite", &[])?;
    query(&db, &jobs).unwrap();
    assert_eq!(scalar(&db, "SELECT COUNT(*) FROM patch"), 2);
    for revision in [1, 2] {
        db.execute_batch(&format!(
            "UPDATE _tq_delivery_2 SET revision={revision} WHERE V IS NULL"
        ))
        .unwrap();
        assert_eq!(query(&db, &jobs).unwrap_err(), "pair");
    }
    Ok(())
}

#[test]
fn history_keys_keep_native_scalar_carriers_in_both_dialects() -> Result<()> {
    let key = [
        column("flag", P::Bool, false),
        column("quantity", P::Decimal, false),
        column("event_time", P::Timestamp, false),
        column("day", P::Date, false),
        column("clock", P::Time, false),
    ];
    for dialect in ["snowflake", "sqlite"] {
        let jobs = jobs_with_key(batch(1), dialect, &key)?;
        for job in jobs
            .iter()
            .filter(|j| matches!(j.role, JobRole::PairCheck(_)))
        {
            for index in 0..key.len() {
                assert!(job.sql.contains(&format!("\"key_{index}\"")), "{}", job.sql);
            }
            assert!(job.sql.contains("\"new_revision\""), "{}", job.sql);
            assert!(!job.sql.contains("TO_VARCHAR"), "{}", job.sql);
        }
    }
    Ok(())
}

#[test]
fn history_keys_require_non_null_distinct_scalar_columns() {
    for key in [
        vec![column("tag", P::Variant, false)],
        vec![column("tag", P::Text, true)],
        vec![column("n", P::Int, false), column("n", P::Int, false)],
        vec![column("revision", P::Int, false)],
    ] {
        assert!(jobs_with_key(batch(0), "sqlite", &key).is_err());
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
                "__typeql_keys",
                "_tq_pair_candidates",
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
