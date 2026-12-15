//! Execute the compiled jobs. SQL set differences in both directions check
//! Apply and endpoint equivalence without relying on column display strings.
use super::*;
use crate::refresh::Address;
use rusqlite::{Connection, OptionalExtension};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::validate_batches as interval;

pub(super) fn column(name: &str, ty: P, nullable: bool) -> Column {
    Column {
        name: name.into(),
        nullable,
        physical_type: Some(ty),
        ..Default::default()
    }
}

pub(super) fn batch(kind: BatchKind, rows: u64) -> Batch {
    Batch {
        batch_id: 2,
        kind,
        rows,
        breaking: false,
        published_at: 1700000000,
        published_at_nanos: 0,
        schema_version: None,
        format: None,
        fingerprint: "a".repeat(64),
    }
}

// Exercise the operation protocol independently of declaration resolution.
fn ingest(
    contract: &Changes,
    columns: &[Column],
    key: &[String],
    batch: &Batch,
    dialect: &str,
) -> Result<Vec<Job>> {
    super::ingest(
        &Schema::new(contract, columns, key, key.len() == 1, dialect)?,
        batch,
        None,
    )
}

pub(super) fn contract() -> Changes {
    let graph = BTreeMap::from([
        (
            "pending".into(),
            BTreeSet::from(["paid".into(), "cancelled".into()]),
        ),
        ("paid".into(), BTreeSet::from(["refunded".into()])),
        ("cancelled".into(), BTreeSet::new()),
        ("refunded".into(), BTreeSet::new()),
    ]);
    Changes {
        input: Address {
            database: "raw".into(),
            table: "stream".into(),
        },
        allow_delete: false,
        on_schema_change: Default::default(),
        mutable: BTreeMap::from([
            ("AMOUNT".into(), Mutation::Any),
            ("STATUS".into(), Mutation::Graph(graph)),
        ]),
    }
}

fn fields() -> Vec<Column> {
    vec![
        column("ID", P::Int, false),
        column("BUYER", P::Int, true),
        column("AMOUNT", P::Decimal, true),
        column("STATUS", P::Text, false),
    ]
}

fn fixture(baseline: &str, input: &str) -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "ATTACH ':memory:' AS raw;
        CREATE TEMP TABLE _tq_old(ID, BUYER, AMOUNT, STATUS);
        CREATE TABLE raw.stream(_batch_id,_seq,_op,ID,BUYER,AMOUNT,STATUS);",
    )
    .unwrap();
    if !baseline.is_empty() {
        db.execute_batch(&format!("INSERT INTO _tq_old VALUES {baseline}"))
            .unwrap();
    }
    if !input.is_empty() {
        db.execute_batch(&format!("INSERT INTO raw.stream VALUES {input}"))
            .unwrap();
    }
    db
}

#[test]
fn versioned_delivery_uses_the_mapped_stage_even_without_fact_metadata() -> Result<()> {
    let columns = fields();
    let rules = contract();
    let delivery = batch(BatchKind::Snapshot, 1);
    for dialect in ["sqlite", "snowflake"] {
        let schema = Schema::new(&rules, &columns, &["ID".into()], true, dialect)?;
        assert_eq!(schema.delivery(&delivery), "raw.stream");
        let mapped = Batch {
            schema_version: Some(2),
            format: Some("mapped".into()),
            ..delivery.clone()
        };
        let jobs = super::ingest(&schema, &mapped, None)?;
        assert!(jobs.iter().all(|job| job.sql.contains("_tq_delivery_2")));
        assert!(!jobs.iter().any(|job| job.sql.contains("raw.stream")));
    }
    Ok(())
}

pub(super) fn scalar(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |row| row.get(0))
        .unwrap_or_else(|e| panic!("{e}\n{sql}"))
}

pub(super) fn query(db: &Connection, jobs: &[Job]) -> std::result::Result<(), String> {
    for job in jobs {
        match &job.role {
            JobRole::Check => {
                let violation = db
                    .query_row(&job.sql, [], |r| r.get::<_, String>(0))
                    .optional()
                    .unwrap_or_else(|e| panic!("{e}\n{}", job.sql));
                if let Some(reason) = violation {
                    return Err(reason);
                }
            }
            JobRole::Patch { batch: Some(_) } => {
                db.execute_batch(&format!(
                    "DROP TABLE IF EXISTS temp.patch;
                    CREATE TEMP TABLE patch AS {}",
                    job.sql
                ))
                .unwrap_or_else(|e| panic!("{e}\n{}", job.sql));
            }
            _ => panic!("unexpected source job"),
        }
    }
    Ok(())
}

fn execute(db: &Connection, rules: &Changes, batch: &Batch) -> std::result::Result<(), String> {
    let jobs = ingest(rules, &fields(), &["ID".into()], batch, "sqlite").unwrap();
    assert!(matches!(
        jobs.last().unwrap().role,
        JobRole::Patch { batch: Some(2) }
    ));
    query(db, &jobs)
}

#[test]
fn sqlite_endpoints_preserve_native_numeric_observations_and_exact_integers() {
    let rows = "(1,7,1,'paid'),(2,7,1.0,'paid'),(3,7,9007199254740993,'paid'),(4,7,NULL,'paid')";
    let input = "(2,1,'update',1,7,1.0,'paid'),
                 (2,2,'update',2,7,1,'paid'),
                 (2,3,'update',3,7,9007199254740992,'paid'),
                 (2,4,'update',4,7,NULL,'paid')";
    for kind in [BatchKind::Delta, BatchKind::Snapshot] {
        let db = fixture(rows, input);
        let packet = batch(kind, 4);
        let mut rules = contract();
        execute(&db, &rules, &packet).unwrap();
        assert_eq!(scalar(&db, "SELECT count(*) FROM patch"), 3);
        assert_eq!(
            scalar(
                &db,
                "SELECT count(*) FROM patch WHERE changed_AMOUNT AND write_AMOUNT
                    AND NOT changed_BUYER AND NOT changed_ID
                    AND typeof(old_AMOUNT) <> typeof(new_AMOUNT)"
            ),
            2
        );
        assert_eq!(
            scalar(&db, "SELECT old_AMOUNT FROM patch WHERE new_ID = 3"),
            9007199254740993
        );
        rules.mutable.remove("AMOUNT");
        let db = fixture("(1,7,1,'paid')", "(2,1,'update',1,7,1.0,'paid')");
        let packet = batch(kind, 1);
        assert_eq!(
            execute(&db, &rules, &packet).unwrap_err(),
            "immutable AMOUNT"
        );
        let jobs = ingest(&rules, &fields(), &["ID".into()], &packet, "snowflake").unwrap();
        assert!(jobs.iter().all(|job| !job.sql.contains("TYPEOF(")));
    }
}

#[test]
fn raw_boundary_is_a_contiguous_published_suffix() {
    assert!(interval(0, &[]).is_err());
    let initial = Batch {
        batch_id: 1,
        ..batch(BatchKind::Snapshot, 0)
    };
    let next = batch(BatchKind::Delta, 0);
    assert!(interval(0, &[initial.clone(), next.clone()]).is_ok());
    assert!(interval(1, &[]).is_ok());
    assert!(interval(0, std::slice::from_ref(&next)).is_err());
    assert!(interval(2, std::slice::from_ref(&next)).is_err());
    assert!(interval(u64::MAX, std::slice::from_ref(&next)).is_err());
    assert!(interval(
        1,
        &[Batch {
            fingerprint: String::new(),
            ..next.clone()
        }]
    )
    .is_err());
    assert!(interval(
        0,
        &[Batch {
            kind: BatchKind::Delta,
            ..initial
        }]
    )
    .is_err());
}

#[test]
fn untrusted_rows_are_checked_before_grouping_even_for_breaking() {
    let rules = contract();
    for (ops, rows, expected) in [
        ("", 1, "row count"),
        (
            "(2,1,'delete',1,NULL,NULL,NULL),(2,1,'update',1,2,3,'paid')",
            2,
            "missing or duplicate _seq",
        ),
        ("(2,0,'update',1,2,3,'paid')", 1, "invalid _seq"),
        (
            "(2,1.5,'delete',1,NULL,NULL,NULL),(2,2,'update',1,2,3,'paid')",
            2,
            "invalid _seq",
        ),
        ("(2,1,NULL,1,2,3,'paid')", 1, "invalid _op"),
        ("(2,1,'delete',NULL,NULL,NULL,NULL)", 1, "missing ID"),
        (
            "(2,1,'delete','1',NULL,NULL,NULL)",
            1,
            "invalid type for ID",
        ),
        (
            "(2,1,'update',1,2,'abc','paid')",
            1,
            "invalid type for AMOUNT",
        ),
        (
            "(2,1,'update',1,2,1e999,'paid'),(2,2,'update',1,2,1,'paid')",
            2,
            "invalid type for AMOUNT",
        ),
        (
            "(2,1,'update',1,2,-1e999,'paid')",
            1,
            "invalid type for AMOUNT",
        ),
        ("(2,1,'update',1,2,3,NULL)", 1, "missing STATUS"),
        (
            "(2,1,'update',1,2,3,'alien'),(2,2,'update',1,2,3,'paid')",
            2,
            "unknown vertex for STATUS",
        ),
    ] {
        let db = fixture("", ops);
        let b = Batch {
            breaking: true,
            ..batch(BatchKind::Delta, rows)
        };
        assert_eq!(execute(&db, &rules, &b).unwrap_err(), expected, "{ops}");
    }
}

const INITIAL: &str = "(1,7,5,'pending')";

#[test]
fn hidden_illegal_edges_and_immutable_null_changes_precede_endpoint_selection() {
    for (ops, reason) in [
        (
            "(2,1,'update',1,7,5,'refunded'),(2,2,'update',1,7,5,'pending')",
            "forbidden edge for STATUS",
        ),
        (
            "(2,2,'update',1,7,5,'pending'),(2,1,'update',1,7,5,'paid')",
            "forbidden edge for STATUS",
        ),
        (
            "(2,1,'update',1,NULL,5,'pending'),(2,2,'update',1,7,5,'pending')",
            "immutable BUYER",
        ),
        (
            "(2,1,'delete',1,NULL,NULL,NULL),(2,2,'update',1,7,5,'pending')",
            "delete forbidden",
        ),
    ] {
        let db = fixture(INITIAL, ops);
        let mut b = batch(BatchKind::Delta, 2);
        assert_eq!(execute(&db, &contract(), &b).unwrap_err(), reason);
        b.breaking = true;
        execute(&db, &contract(), &b).unwrap();
        assert_eq!(scalar(&db, "SELECT COUNT(*) FROM patch"), 0);
        b.breaking = false;
        assert_eq!(execute(&db, &contract(), &b).unwrap_err(), reason);
    }
}

#[test]
fn previous_delete_is_a_real_absence_and_a_missing_delete_is_a_noop() {
    let mut rules = contract();
    let db = fixture(INITIAL, "(2,1,'delete',8,NULL,NULL,NULL)");
    execute(&db, &rules, &batch(BatchKind::Delta, 1)).unwrap();
    assert_eq!(scalar(&db, "SELECT COUNT(*) FROM patch"), 0);
    let db = fixture(
        INITIAL,
        "(2,1,'delete',1,NULL,NULL,NULL),(2,2,'update',1,8,NULL,'refunded'),
         (2,3,'update',9,9,10,'paid'),(2,4,'delete',9,NULL,NULL,NULL)",
    );
    rules.allow_delete = true;
    execute(&db, &rules, &batch(BatchKind::Delta, 4)).unwrap();
    assert_eq!(scalar(&db, "SELECT COUNT(*) FROM patch"), 1);
    assert_eq!(
        scalar(
            &db,
            "SELECT was_present AND is_present AND old_BUYER = 7 AND new_BUYER = 8
        AND new_AMOUNT IS NULL AND changed_AMOUNT AND write_AMOUNT AND NOT changed_ID FROM patch"
        ),
        1
    );
}

#[test]
fn snapshots_include_paths_through_absence_but_deltas_check_every_edge() {
    let mut rules = contract();
    rules.allow_delete = true;
    let db = fixture(
        "(1,7,5,'refunded')",
        "(2,1,'delete',1,NULL,NULL,NULL),(2,2,'update',1,8,NULL,'pending')",
    );
    execute(&db, &rules, &batch(BatchKind::Delta, 2)).unwrap();
    db.execute_batch(
        "ALTER TABLE patch RENAME TO delta;
         DELETE FROM raw.stream WHERE _seq=1;
         UPDATE raw.stream SET _seq=1;",
    )
    .unwrap();
    let snapshot = batch(BatchKind::Snapshot, 1);
    execute(&db, &rules, &snapshot).unwrap();
    assert_eq!(scalar(&db, "SELECT COUNT(*) FROM patch"), 1);
    for (a, b) in [("delta", "patch"), ("patch", "delta")] {
        let diff = format!("SELECT COUNT(*) FROM (SELECT * FROM {a} EXCEPT SELECT * FROM {b})");
        assert_eq!(scalar(&db, &diff), 0);
    }

    let delta = batch(BatchKind::Delta, 1);
    assert_eq!(execute(&db, &rules, &delta).unwrap_err(), "immutable BUYER");
    db.execute_batch("UPDATE raw.stream SET BUYER=7").unwrap();
    assert_eq!(
        execute(&db, &rules, &delta).unwrap_err(),
        "forbidden edge for STATUS"
    );
    db.execute_batch("UPDATE raw.stream SET STATUS='bogus'")
        .unwrap();
    assert_eq!(
        execute(&db, &rules, &snapshot).unwrap_err(),
        "unknown vertex for STATUS"
    );
}

#[test]
fn only_a_published_unique_snapshot_can_delete_omissions() {
    let rules = contract();
    let mut b = batch(BatchKind::Snapshot, 0);
    let db = fixture(INITIAL, "");
    assert_eq!(execute(&db, &rules, &b).unwrap_err(), "delete forbidden");
    b.breaking = true;
    execute(&db, &rules, &b).unwrap();
    assert_eq!(
        scalar(
            &db,
            "SELECT was_present AND NOT is_present AND old_ID = 1
        AND new_ID IS NULL AND NOT write_AMOUNT FROM patch"
        ),
        1
    );
    let db = fixture(INITIAL, "(2,1,'delete',1,NULL,NULL,NULL)");
    b.rows = 1;
    assert_eq!(execute(&db, &rules, &b).unwrap_err(), "invalid _op");
    let db = fixture(
        "",
        "(2,1,'update',1,7,5,'pending'),(2,2,'update',1,8,7,'paid')",
    );
    b.rows = 2;
    assert_eq!(execute(&db, &rules, &b).unwrap_err(), "duplicate key");
}

#[test]
fn delta_and_reachable_snapshot_give_the_same_typed_patch() {
    let db = fixture(
        INITIAL,
        "(2,3,'update',1,7,NULL,'refunded'),
        (2,1,'update',1,7,10,'paid'),(2,2,'update',2,NULL,NULL,'cancelled'),
        (3,1,'update',99,99,NULL,'pending')",
    );
    let rules = contract();
    execute(&db, &rules, &batch(BatchKind::Delta, 3)).unwrap();
    db.execute_batch(
        "ALTER TABLE patch RENAME TO delta;
        DELETE FROM raw.stream WHERE _seq=1;
        UPDATE raw.stream SET _seq=1 WHERE _seq=3;",
    )
    .unwrap();
    assert_eq!(
        execute(&db, &rules, &batch(BatchKind::Delta, 2)).unwrap_err(),
        "forbidden edge for STATUS"
    );
    execute(&db, &rules, &batch(BatchKind::Snapshot, 2)).unwrap();
    assert_eq!(scalar(&db, "SELECT COUNT(*) FROM patch"), 2);
    assert_eq!(
        scalar(
            &db,
            "SELECT COUNT(*) FROM (SELECT * FROM delta EXCEPT SELECT * FROM patch)"
        ),
        0
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT COUNT(*) FROM (SELECT * FROM patch EXCEPT SELECT * FROM delta)"
        ),
        0
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT NOT was_present AND is_present AND new_AMOUNT IS NULL
        AND changed_AMOUNT AND write_AMOUNT FROM patch WHERE new_ID = 2"
        ),
        1
    );
    db.execute_batch(
        "UPDATE raw.stream SET STATUS='cancelled' WHERE ID=1;
        UPDATE _tq_old SET STATUS='paid';",
    )
    .unwrap();
    assert_eq!(
        execute(&db, &rules, &batch(BatchKind::Snapshot, 2)).unwrap_err(),
        "unreachable state for STATUS"
    );
}

#[test]
fn nullable_composite_keys_use_all_roles_and_an_independent_presence_witness() {
    let db = fixture(
        "",
        "(2,1,'update',1,NULL,8,'paid'),(2,2,'update',1,9,5,'paid')",
    );
    db.execute_batch("INSERT INTO _tq_old VALUES (1,NULL,5,'paid'), (1,9,5,'paid')")
        .unwrap();
    for kind in [BatchKind::Delta, BatchKind::Snapshot] {
        let jobs = ingest(
            &contract(),
            &fields(),
            &["ID".into(), "BUYER".into()],
            &batch(kind, 2),
            "sqlite",
        )
        .unwrap();
        query(&db, &jobs).unwrap();
        assert_eq!(scalar(&db, "SELECT COUNT(*) FROM patch"), 1);
        assert_eq!(
            scalar(
                &db,
                "SELECT old_BUYER IS NULL AND old_AMOUNT=5 AND new_AMOUNT=8 FROM patch"
            ),
            1
        );
    }
}

#[test]
fn a_single_nullable_tuple_role_matches_null_and_still_rejects_duplicate_rows() {
    let rules = contract();
    let mut columns = fields();
    columns[0].nullable = true;
    let key = ["ID".to_string()];
    let db = fixture("(NULL,7,5,'paid')", "(2,1,'update',NULL,7,8,'paid')");
    let packet = batch(BatchKind::Delta, 1);
    let scalar_jobs = ingest(&rules, &columns, &key, &packet, "sqlite").unwrap();
    assert_eq!(query(&db, &scalar_jobs).unwrap_err(), "missing ID");
    let schema = Schema::new(&rules, &columns, &key, false, "sqlite").unwrap();
    for kind in [BatchKind::Delta, BatchKind::Snapshot] {
        let jobs = super::ingest(&schema, &batch(kind, 1), None).unwrap();
        query(&db, &jobs).unwrap();
        assert_eq!(scalar(&db, "SELECT COUNT(*) FROM patch"), 1);
        assert_eq!(
            scalar(
                &db,
                "SELECT was_present AND is_present AND old_ID IS NULL
            AND new_ID IS NULL AND old_AMOUNT=5 AND new_AMOUNT=8 FROM patch"
            ),
            1
        );
    }
    db.execute_batch("INSERT INTO raw.stream VALUES(2,2,'update',NULL,7,9,'paid')")
        .unwrap();
    let duplicate = super::ingest(&schema, &batch(BatchKind::Snapshot, 2), None).unwrap();
    assert_eq!(query(&db, &duplicate).unwrap_err(), "duplicate key");
}

#[test]
fn tightening_checks_the_current_vertices_and_keys_without_new_operations() {
    let jobs = validate_state(
        &Schema::new(&contract(), &fields(), &["ID".into()], true, "sqlite").unwrap(),
    )
    .unwrap();
    let db = fixture(INITIAL, "");
    query(&db, &jobs).unwrap();
    db.execute_batch("UPDATE _tq_old SET STATUS='other'")
        .unwrap();
    assert_eq!(query(&db, &jobs).unwrap_err(), "unknown vertex for STATUS");
    db.execute_batch("UPDATE _tq_old SET STATUS='paid'; INSERT INTO _tq_old SELECT * FROM _tq_old")
        .unwrap();
    assert_eq!(query(&db, &jobs).unwrap_err(), "duplicate key");
}

#[test]
fn composing_steps_and_applying_each_step_agree_even_when_changes_cancel() {
    // ID 1 returns to the initial value, 2 has a transient presence,
    // 3 survives with a new amount and 4 remains untouched.
    let mut rules = contract();
    rules.allow_delete = true;
    let db = fixture(
        "(1,7,5,'pending'),(3,8,7,'paid'),(4,8,9,'paid')",
        "(2,1,'update',1,7,6,'pending'),(2,2,'update',2,NULL,NULL,'paid'),
        (2,3,'update',3,8,NULL,'paid'),(3,1,'delete',2,NULL,NULL,NULL),
        (3,2,'update',1,7,5,'pending'),(3,3,'update',3,8,10,'paid')",
    );
    db.execute_batch("CREATE TEMP TABLE initial AS SELECT * FROM _tq_old")
        .unwrap();
    // In the oracle Apply first asserts the intermediate side, including
    // presence. An absent key and a present row with NULL slots are distinct.
    let apply = "
        DELETE FROM _tq_old WHERE ID IN (SELECT old_ID FROM patch WHERE was_present);
        INSERT INTO _tq_old SELECT new_ID, new_BUYER, new_AMOUNT, new_STATUS
          FROM patch WHERE is_present;";
    let seam = "SELECT COUNT(*) FROM patch p
        LEFT JOIN _tq_old s ON s.ID=coalesce(p.old_ID,p.new_ID)
        WHERE (s.ID IS NOT NULL) <> p.was_present
           OR s.BUYER IS DISTINCT FROM p.old_BUYER
           OR s.AMOUNT IS DISTINCT FROM p.old_AMOUNT
           OR s.STATUS IS DISTINCT FROM p.old_STATUS";
    for batch_id in [2, 3] {
        let b = Batch {
            batch_id,
            ..batch(BatchKind::Delta, 3)
        };
        let jobs = ingest(&rules, &fields(), &["ID".into()], &b, "sqlite").unwrap();
        query(&db, &jobs).unwrap();
        assert_eq!(scalar(&db, seam), 0);
        db.execute_batch(apply).unwrap();
    }
    db.execute_batch(
        "CREATE TEMP TABLE sequential AS SELECT * FROM _tq_old;
        DELETE FROM _tq_old; INSERT INTO _tq_old SELECT * FROM initial;
        UPDATE raw.stream SET _seq = _seq + 3, _batch_id=2 WHERE _batch_id=3",
    )
    .unwrap();
    execute(&db, &rules, &batch(BatchKind::Delta, 6)).unwrap();
    assert_eq!(scalar(&db, "SELECT COUNT(*) FROM patch"), 1);
    assert_eq!(
        scalar(
            &db,
            "SELECT old_ID=3 AND old_AMOUNT=7 AND new_AMOUNT=10 FROM patch"
        ),
        1
    );
    assert_eq!(scalar(&db, seam), 0);
    db.execute_batch(apply).unwrap();
    assert_eq!(scalar(&db, "SELECT COUNT(*) FROM _tq_old"), 3);
    assert_eq!(
        scalar(
            &db,
            "SELECT COUNT(*) FROM (SELECT * FROM sequential EXCEPT SELECT * FROM _tq_old)"
        ),
        0
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT COUNT(*) FROM (SELECT * FROM _tq_old EXCEPT SELECT * FROM sequential)"
        ),
        0
    );
}

#[test]
fn assignment_masks_separate_backfill_and_full_rewrite_from_logical_changes() {
    relation::with_interning(|| {
        let db = Connection::open_in_memory().unwrap();
        let mask = |introduced: bool, full: bool| {
            let (output, predicate) = patch(
                Sql::bool(true),
                Sql::bool(true),
                [(
                    "AMOUNT".into(),
                    typed_null(P::Int),
                    typed_null(P::Int),
                    introduced,
                )],
                full,
            );
            let mut select = Select::new(output);
            select.clauses.push(Clause::Where(vec![predicate]));
            let query = relation::print_for(&[], &select.query(), Dialect::Sqlite).unwrap();
            scalar(
                &db,
                &format!(
                    "SELECT COUNT(*) FROM ({query}) WHERE write_AMOUNT AND NOT changed_AMOUNT"
                ),
            )
        };
        assert_eq!(mask(true, false), 1);
        assert_eq!(mask(false, true), 1);
        assert_eq!(mask(false, false), 0);
        let (_, emit_unit) = patch(Sql::bool(true), Sql::bool(true), [], true);
        assert_eq!(emit_unit.constant_bool(), Some(true));
    });
}

#[test]
fn empty_and_null_sided_snapshots_are_distinct() {
    let rules = contract();
    let db = fixture("", "");
    execute(&db, &rules, &batch(BatchKind::Snapshot, 0)).unwrap();
    assert_eq!(scalar(&db, "SELECT COUNT(*) FROM patch"), 0);
    db.execute_batch("INSERT INTO raw.stream VALUES(2,1,'update',NULL,NULL,NULL,NULL)")
        .unwrap();
    let jobs = ingest(
        &rules,
        &[column("AMOUNT", P::Int, true)],
        &[],
        &batch(BatchKind::Snapshot, 1),
        "sqlite",
    )
    .unwrap();
    query(&db, &jobs).unwrap();
    assert_eq!(scalar(&db,"SELECT NOT was_present AND is_present AND changed_AMOUNT AND new_AMOUNT IS NULL FROM patch"), 1);
}

#[test]
fn both_dialects_lower_the_same_event_order_and_checks() {
    let rules = contract();
    let b = batch(BatchKind::Delta, 2);
    let plan = |dialect| ingest(&rules, &fields(), &["ID".into()], &b, dialect).unwrap();
    let sqlite = plan("sqlite");
    let snowflake = plan("snowflake");
    assert_eq!(sqlite.len(), snowflake.len());
    for (a, b) in sqlite.iter().zip(snowflake.iter()) {
        assert_eq!(a.id, b.id);
        assert_eq!(a.role, b.role);
        if a.id.ends_with("transitions") {
            for sql in [&a.sql, &b.sql] {
                assert!(
                    sql.contains("LAG(")
                        && sql.contains("PARTITION BY")
                        && sql.contains("ORDER BY"),
                    "{sql}"
                );
            }
        }
    }
}
