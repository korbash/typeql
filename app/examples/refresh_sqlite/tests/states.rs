//! This fixture supplies small independent patch jobs. End-to-end tests
//! exercise the compiler's state validation and normalization separately.
use super::*;
use sha2::{Digest, Sha256};

mod adoption;
mod publication;

// Every column of this fixture is an INTEGER. Include the service column
// in canonical name order ([V,] _batch_id, id, revision), not declaration order.
fn hash(rows: &[&[i64]]) -> String {
    fn h(value: &str) -> String {
        format!("{:x}", Sha256::digest(value.as_bytes()))
    }
    let mut digests = rows
        .iter()
        .map(|row| {
            let cells = row
                .iter()
                .map(|value| h(&format!("INTEGER:{}", h(&value.to_string()))))
                .collect::<String>();
            h(&cells)
        })
        .collect::<Vec<_>>();
    digests.sort_unstable();
    h(&digests
        .chunks(4096)
        .map(|chunk| h(&chunk.concat()))
        .collect::<String>())
}

fn fixture() -> Result<(Fixture, RefreshPlan)> {
    let f = Fixture::new()?;
    let db = f.source()?;
    db.execute_batch(r#"
        DROP TABLE BATCHES;
        CREATE TABLE BATCHES(source,batch_id,version,schema_version,kind,breaking,
                             published_at,parts,rows,content_hash);
        CREATE TABLE SCHEMAS(source,schema_version,version,input_table,layout,columns);
        CREATE TABLE GONE(_batch_id INTEGER NOT NULL, revision INTEGER NOT NULL, id INTEGER NOT NULL);
        CREATE TABLE LIVE(V INTEGER NOT NULL, _batch_id INTEGER NOT NULL, revision INTEGER NOT NULL, id INTEGER NOT NULL);
        INSERT INTO SCHEMAS VALUES('raw.EVENTS',8,0,'GONE',
          '{"_batch_id":{"type":"INTEGER","nullable":false},"revision":{"type":"INTEGER","nullable":false},"id":{"type":"INTEGER","nullable":false}}',
          '{"id":"id"}');
        INSERT INTO SCHEMAS SELECT source,4,1,'LIVE',
          json_set(layout,'$.V',json('{"type":"INTEGER","nullable":false}')),'{"id":"id","V":"V"}' FROM SCHEMAS;
        INSERT INTO LIVE VALUES(42,1,1,10);
    "#)?;
    db.execute(
        "INSERT INTO BATCHES VALUES
          ('raw.EVENTS',1,1,4,'snapshot',0,'2026-01-01T00:00:00.000000007Z','[0,1]',1,?1),
          ('raw.EVENTS',1,0,8,'snapshot',0,'2026-01-01T00:00:00.000000007Z','[0,1]',0,?2)",
        [hash(&[&[42, 1, 10, 1]]), hash(&[])],
    )?;
    let mut plan = f.plan();
    plan.version = HISTORY_VERSION;
    plan.definition.key = vec!["id".into(), "revision".into()];
    plan.definition.slots[0].name = "id".into();
    plan.definition.refresh_semantics = Some(RefreshSemantics::V2);
    plan.definition.slots.extend([
        Slot {
            nullable: false,
            ..slot("revision")
        },
        Slot {
            nullable: false,
            ..slot("FIRST_ID")
        },
        Slot {
            nullable: false,
            ty: "text".into(),
            ..slot("GEN")
        },
        slot("VER"),
    ]);
    plan.definition.history = Some(HistoryContract {
        identity: "events".into(),
        key: vec!["id".into()],
        revision: "revision".into(),
        version: "VER".into(),
        generation: "GEN".into(),
        batch_id: "FIRST_ID".into(),
        branches: BTreeMap::from([
            (0, BTreeMap::new()),
            (1, BTreeMap::from([("V".into(), false)])),
        ]),
        branch_formulas: BTreeMap::from([
            (0, BTreeMap::new()),
            (1, BTreeMap::from([("V".into(), "value".into())])),
        ]),
    });
    plan.seal();
    Ok((f, plan))
}

fn bound(f: &Fixture, plan: RefreshPlan) -> Result<RefreshPlan> {
    let d = f.discover(plan.clone())?;
    bind(plan, d)
}

fn delivery_jobs(plan: &RefreshPlan, id: u64) -> Vec<Job> {
    let mut jobs = vec![];
    let source = quote(&Stage::Delivery(id).name());
    let fields = slots(&plan.definition, |s| {
        format!("NULL AS old_{s}, r.{s} AS new_{s}, 1 AS changed_{s}, 1 AS write_{s}")
    });
    jobs.push(Job {
        id: format!("check{id}"),
        role: JobRole::Check,
        sql: format!("SELECT * FROM temp.{source} WHERE revision IS NULL"),
    });
    jobs.push(Job {
            id: format!("patch{id}"),
            role: JobRole::Patch { batch: Some(id) },
            sql: format!(
                "SELECT DISTINCT 0 AS was_present, 1 AS is_present, {fields}
                 FROM temp.{source} r LEFT JOIN temp._tq_old o ON o.id=r.id AND o.revision=r.revision
                 WHERE o.id IS NULL"
            ),
        });

    jobs
}

fn bind(mut plan: RefreshPlan, d: Discovery) -> Result<RefreshPlan> {
    plan.schema_changes = plan.definition.schema_changes(&d, &plan.request.dialect)?;
    for batch in &d.intervals[0].batches {
        let id = batch.batch_id;
        plan.jobs.extend(delivery_jobs(&plan, id));
    }
    if plan.jobs.is_empty() {
        plan.action = Action::Verify;
    }
    plan.request.discovery = Some(d);
    plan.seal();
    Ok(plan)
}

#[test]
fn multipart_manifest_checks_presence_metadata_ownership_and_layout() -> Result<()> {
    for sql in [
        "DELETE FROM BATCHES WHERE version=0",
        "INSERT INTO BATCHES SELECT * FROM BATCHES WHERE version=0",
        "UPDATE BATCHES SET breaking=1 WHERE version=0",
        "UPDATE BATCHES SET parts='[1,0]'",
        "UPDATE BATCHES SET parts='[0]' WHERE version=0",
        "UPDATE BATCHES SET schema_version=4 WHERE version=0",
        "UPDATE BATCHES SET published_at='2026-01-01T00:00:00.000000008Z' WHERE version=0",
        "UPDATE BATCHES SET kind='delta'",
        "UPDATE BATCHES SET batch_id=2",
        "UPDATE BATCHES SET rows=1 WHERE version=0",
        "UPDATE LIVE SET V=41",
        "UPDATE SCHEMAS SET layout='{}' WHERE version=0",
        "INSERT INTO SCHEMAS SELECT * FROM SCHEMAS WHERE version=0",
        "INSERT INTO SCHEMAS VALUES('raw.OTHER',9,0,'live','{}','{}')",
    ] {
        let (f, plan) = fixture()?;
        let source = f.source()?;
        source.execute_batch(sql)?;
        let db = connection()?;
        db.execute("ATTACH ? AS raw", [read_only(f.0.raw.as_ref().unwrap())?])?;
        assert!(
            discovery::states::discover(
                &db,
                &f.0.registry,
                &plan.definition,
                discovery::Window {
                    after: 0,
                    through: 1,
                    recheck: false
                }
            )
            .is_err(),
            "{sql}"
        );
        assert!(!f.0.path.exists());
    }
    Ok(())
}

#[test]
fn empty_deleted_part_requires_exact_non_null_catalog_columns() -> Result<()> {
    for (name, declared) in [
        ("ID", "INTEGER NOT NULL"),
        ("id", "INTEGER"),
        ("id", "INTEGER PRIMARY KEY"),
        ("REVISION", "INTEGER NOT NULL"),
        ("revision", "INTEGER"),
    ] {
        let (f, plan) = fixture()?;
        let other = if name.eq_ignore_ascii_case("id") {
            "revision"
        } else {
            "id"
        };
        // Make SCHEMAS match the altered DDL. The catalog comparison alone
        // cannot detect that this empty part violates the history contract.
        f.source()?.execute_batch(&format!(r#"
            ALTER TABLE GONE RENAME TO OLD_GONE;
            CREATE TABLE GONE(_batch_id INTEGER NOT NULL, {other} INTEGER NOT NULL, {name} {declared});
            UPDATE SCHEMAS SET layout = (
                SELECT json_group_object(name, json_object('type', type, 'nullable',
                    json(CASE WHEN "notnull" THEN 'false' ELSE 'true' END)))
                FROM pragma_table_info('GONE')
            ) WHERE version=0;
        "#))?;
        let error = f.discover(plan).unwrap_err();
        assert!(error.to_string().contains("NOT NULL"), "{error}");
        assert!(!f.0.path.exists());
    }
    Ok(())
}

#[test]
fn an_empty_history_still_requires_both_declared_not_null_constraints() -> Result<()> {
    for name in ["id", "revision"] {
        let (f, plan) = fixture()?;
        let raw = f.source()?;
        raw.execute_batch("DELETE FROM LIVE")?;
        raw.execute("UPDATE BATCHES SET rows=0, content_hash=?", [hash(&[])])?;
        f.execute(bound(&f, plan.clone())?)?;
        let db = f.current()?;
        let ddl: String =
            db.query_row("SELECT sql FROM sqlite_schema WHERE name='T'", [], |r| {
                r.get(0)
            })?;
        let weaker = ddl.replace(
            &format!("{} INTEGER NOT NULL", quote(name)),
            &format!("{} INTEGER", quote(name)),
        );
        assert_ne!(ddl, weaker);
        db.execute_batch(&format!("ALTER TABLE T RENAME TO original; {weaker}"))?;
        assert!(f.discover(plan).is_err());
    }
    Ok(())
}

#[test]
fn legacy_names_only_conflict_with_actual_batch_registries() -> Result<()> {
    let (f, mut plan) = fixture()?;
    f.execute(bound(&f, plan.clone())?)?;
    plan.definition.address.table = "LEGACY__typeql_batches".into();
    storage::validate(&plan.definition)?;
    let db = connection()?;
    db.execute("ATTACH ? AS mart", [read_only(&f.0.path)?])?;
    let mut address = Address {
        database: "mart".into(),
        table: plan.definition.address.table,
    };
    assert!(!storage::is_batch_table(&db, &address)?);
    address.table = "t__TYPEQL_BATCHES".into();
    assert!(storage::is_batch_table(&db, &address)?);
    assert!(storage::checked_head(&db, &address, &f.0.scope).is_err());
    Ok(())
}

#[test]
fn duplicate_sensitive_hash_and_exact_state_projection() -> Result<()> {
    let (f, mut plan) = fixture()?;
    for mut duplicate in plan.definition.slots.clone() {
        if duplicate.name != "V" {
            duplicate.name.push_str("_COPY");
            plan.definition.slots.push(duplicate);
        }
    }
    plan.seal();
    let raw = f.source()?;
    raw.execute_batch(
        "INSERT INTO LIVE VALUES(12,2,7,11),(42,2,1,10),(12,2,7,11);
         INSERT INTO GONE VALUES(2,8,11);",
    )?;
    raw.execute(
        "INSERT INTO BATCHES VALUES
         ('raw.EVENTS',2,1,4,'delta',1,123,'[0,1]',3,?1),
         ('raw.EVENTS',2,0,8,'delta',1,123,'[0,1]',1,?2)",
        [
            hash(&[&[42, 2, 10, 1], &[12, 2, 11, 7], &[12, 2, 11, 7]]),
            hash(&[&[2, 11, 8]]),
        ],
    )?;
    let db = connection()?;
    db.execute("ATTACH ? AS raw", [read_only(f.0.raw.as_ref().unwrap())?])?;
    db.execute_batch("ATTACH ':memory:' AS dwh")?;
    let (cut, _) = pins::discover(&db, &plan, &f.0, now()?.as_secs())?;
    let raw_input = &cut.intervals[0];
    assert_eq!(raw_input.batches[0].published_at_nanos, 7);
    assert_eq!(raw_input.batches[1].rows, 4);
    assert!(raw_input.breaking);
    let d = &plan.definition;
    super::super::states::prepare(&db, d, d.history.as_ref().unwrap(), &cut)?;
    let delivery = quote(&Stage::Delivery(2).name());
    let rows = db.query_row(
        &format!(
            "SELECT count(*) FROM temp.{delivery} WHERE GEN=? AND FIRST_ID=2 AND _batch_id=2
          AND id_COPY IS id AND revision_COPY IS revision AND VER_COPY IS VER
          AND FIRST_ID_COPY IS FIRST_ID AND GEN_COPY IS GEN
          AND ((VER IS NULL AND V IS NULL AND revision=8) OR (VER=1 AND V IS NOT NULL))"
        ),
        [&raw_input.to.generation],
        |r| r.get::<_, u64>(0),
    )?;
    assert_eq!(rows, 4);
    raw.execute("UPDATE LIVE SET V=41 WHERE _batch_id=2 AND V=42", [])?;
    assert!(pins::discover(&db, &plan, &f.0, now()?.as_secs()).is_err());
    Ok(())
}

#[test]
fn crash_replay_prefix_and_recovery_keep_deleted_and_first_batch() -> Result<()> {
    let (mut f, plan) = fixture()?;
    f.0.max_batches = 1;
    let raw = f.source()?;
    raw.execute_batch(
        "INSERT INTO GONE VALUES(2,10,10);
         INSERT INTO LIVE VALUES(42,2,1,10);",
    )?;
    raw.execute(
        "INSERT INTO BATCHES VALUES
         ('raw.EVENTS',2,1,4,'delta',0,2,'[0,1]',1,?1),
         ('raw.EVENTS',2,0,8,'delta',0,2,'[0,1]',1,?2)",
        [hash(&[&[42, 2, 10, 1]]), hash(&[&[2, 10, 10]])],
    )?;
    let first = bound(&f, plan.clone())?;
    assert_eq!(
        first.request.discovery.as_ref().unwrap().available_through,
        Some(2)
    );
    assert!(!f.0.path.exists());
    let prior = f.execute(first.clone())?;
    let second = bound(&f, plan.clone())?;
    for (original, modified) in [
        ("WHERE o.id IS NULL", "WHERE 0"),
        ("r.GEN AS new_GEN", "'unknown' AS new_GEN"),
    ] {
        let mut missing = second.clone();
        let sql = &mut missing.jobs.last_mut().unwrap().sql;
        *sql = sql.replace(original, modified);
        missing.seal();
        assert!(f
            .execute(missing)
            .unwrap_err()
            .to_string()
            .contains("state patch"));
    }
    for phase in ["before_prepare", "during_prepare", "before_commit"] {
        let mut failed = f.0.clone();
        failed.fail = Some(phase.into());
        let error = failed
            .run(AdapterRequest::Execute(second.clone()))
            .unwrap_err();
        assert!(error.to_string().contains(phase), "{error}");
        let counts: (u64, u64, u64) = f.current()?.query_row(
            "SELECT (SELECT count(*) FROM T), (SELECT count(*) FROM T__typeql_batches),
                    (SELECT count(*) FROM T_CHANGES)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        assert_eq!(counts, (1, 1, 1));
    }
    let committed = f.execute(second.clone())?;
    assert_eq!(
        (committed.counters.operations, committed.counters.inserted),
        (2, 1)
    );
    assert_eq!(committed, f.execute(second)?);
    let seen: Vec<(i64, Option<i64>, i64)> = f
        .current()?
        .prepare("SELECT revision, VER, FIRST_ID FROM T ORDER BY revision")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    assert_eq!(seen, vec![(1, Some(1), 1), (10, None, 2)]);
    let verified = f.execute(bound(&f, plan.clone())?)?;
    assert_eq!(verified.history, committed.history);

    // A replacement may include an updated supplier hash. Both this
    // consumer and a new one must honor the original manifest.
    raw.execute("UPDATE LIVE SET V=1 WHERE _batch_id=1", [])?;
    raw.execute(
        "UPDATE BATCHES SET content_hash=? WHERE batch_id=1 AND version=1",
        [hash(&[&[1, 1, 10, 1]])],
    )?;
    assert!(f
        .discover(plan.clone())
        .unwrap_err()
        .to_string()
        .contains("accepted manifest"));
    let mut other = plan.clone();
    other.definition.target = "shop.Other".into();
    other.request.target = other.definition.target.clone();
    other.definition.address.table = "OTHER".into();
    other.definition.history.as_mut().unwrap().identity = "other".into();
    assert!(f
        .discover(other)
        .unwrap_err()
        .to_string()
        .contains("shared state batch"));
    let db = f.current()?;
    db.execute("UPDATE T SET revision=11 WHERE VER IS NULL", [])?;
    assert!(f
        .discover(plan)
        .unwrap_err()
        .to_string()
        .contains("modified history"));

    let mut offline = f.0.clone();
    offline.raw = None;
    let mut lookup = RecoveryRequest {
        version: HISTORY_VERSION,
        plan_id: first.plan_id.clone(),
        target: first.definition.target.clone(),
        scope: offline.scope.clone(),
        dialect: "sqlite".into(),
    };
    assert_eq!(
        offline.run(AdapterRequest::Recover(lookup.clone()))?,
        AdapterResponse::Recovered {
            plan: Box::new(first.clone()),
            receipt: prior.clone()
        }
    );
    lookup.version = VERSION;
    assert!(offline.run(AdapterRequest::Recover(lookup)).is_err());
    Ok(())
}

#[test]
fn reset_requires_the_complete_old_queue_and_keeps_all_generations() -> Result<()> {
    let (mut f, plan) = fixture()?;
    let first = f.execute(bound(&f, plan.clone())?)?;
    let raw = f.source()?;
    raw.execute_batch(
        "PRAGMA journal_mode=WAL;
         CREATE TABLE NEW_GONE(_batch_id INTEGER NOT NULL, revision INTEGER NOT NULL, id INTEGER NOT NULL);
         CREATE TABLE NEW_LIVE(V INTEGER NOT NULL, _batch_id INTEGER NOT NULL, revision INTEGER NOT NULL, id INTEGER NOT NULL);
         INSERT INTO SCHEMAS SELECT 'raw.NEXT',schema_version,version,'NEW_'||input_table,layout,columns FROM SCHEMAS;
         INSERT INTO NEW_GONE VALUES(1,2,10);"
    )?;
    raw.execute(
        "INSERT INTO BATCHES VALUES
         ('raw.NEXT',1,0,8,'snapshot',0,3,'[0,1]',1,?1),
         ('raw.NEXT',1,1,4,'snapshot',0,3,'[0,1]',0,?2),
         ('raw.EVENTS',2,1,4,'delta',0,2,'[1]',0,?2)",
        [hash(&[&[1, 10, 2]]), hash(&[])],
    )?;
    let mut next = plan.clone();
    next.definition.input = Some(address("raw", "NEXT"));
    next.reads = vec![address("raw", "NEXT")];
    let mut reset = next.clone();
    reset.request.reset = true;
    reset.action = Action::Reset;
    assert!(f
        .discover(reset.clone())
        .unwrap_err()
        .to_string()
        .contains("pending batches"));
    let old = f.execute(bound(&f, plan.clone())?)?;
    f.0.paused_at = Some(first.positions[0].clone());
    assert!(f
        .discover(reset.clone())
        .unwrap_err()
        .to_string()
        .contains("TYPEQL_REFRESH_PAUSED_AT"));
    f.0.paused_at = Some(old.positions[0].clone());
    let switch = bound(&f, reset)?;
    f.0.paused_at = None;
    assert!(f
        .execute(switch.clone())
        .unwrap_err()
        .to_string()
        .contains("TYPEQL_REFRESH_PAUSED_AT"));
    f.0.paused_at = Some(old.positions[0].clone());
    let published = f.execute(switch)?;
    assert_eq!(
        (
            published.counters.rows_before,
            published.counters.rows_after
        ),
        (1, 2)
    );
    assert_ne!(published.publication.generation, old.publication.generation);
    let managed = f.current()?;
    let batch_generations: Vec<String> = managed
        .prepare("SELECT GEN FROM T ORDER BY revision")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    assert_eq!(
        batch_generations,
        [
            old.positions[0].generation.clone(),
            published.positions[0].generation.clone()
        ]
    );
    assert_eq!(
        f.execute(bound(&f, next.clone())?)?.publication,
        published.publication
    );
    let mut reused = plan;
    reused.action = Action::Reset;
    reused.request.reset = true;
    assert!(f
        .discover(reused)
        .unwrap_err()
        .to_string()
        .contains("not yet used"));

    // Even old formats attached only to a retired source still attest
    // the current state and every first-batch reference.
    managed.execute(
        "UPDATE T__typeql_batches SET FORMATS='{}' WHERE GENERATION=?",
        [&old.positions[0].generation],
    )?;
    assert!(f
        .discover(next)
        .unwrap_err()
        .to_string()
        .contains("modified history"));
    Ok(())
}

#[test]
fn empty_transitions_pin_approvals_and_keep_superseded_formats_immutable() -> Result<()> {
    let (mut f, mut plan) = fixture()?;
    plan.definition.on_schema_change = SchemaPolicy::Stop;
    let path = f.0.path.with_extension("json");
    f.0.approvals = Some(path.clone());
    let raw = f.source()?;
    let first = f.execute(bound(&f, plan.clone())?)?;
    raw.execute_batch(
        "CREATE TABLE NEXT(V INTEGER NOT NULL, _batch_id INTEGER NOT NULL, revision INTEGER NOT NULL, id INTEGER NOT NULL);
         INSERT INTO SCHEMAS SELECT source,9,version,'NEXT',layout,columns FROM SCHEMAS WHERE version=1;"
    )?;
    raw.execute(
        "INSERT INTO BATCHES VALUES ('raw.EVENTS',2,1,9,'delta',1,2,'[1]',0,?)",
        [hash(&[])],
    )?;
    let pending = bound(&f, plan.clone())?;
    let [decision] = pending.schema_changes.as_slice() else {
        panic!("expected one transition");
    };
    assert_eq!(decision.decision, SchemaDecision::Stop);
    std::fs::write(&path, serde_json::to_vec(&[&decision.id])?)?;
    let confirmed = bound(&f, plan.clone())?;
    assert_eq!(
        confirmed.schema_changes[0].decision,
        SchemaDecision::Confirmed
    );
    std::fs::write(&path, "[]")?;
    assert!(f
        .execute(confirmed.clone())
        .unwrap_err()
        .to_string()
        .contains("approvals"));
    assert_eq!(f.discover(plan.clone())?.previous, Some(first));
    std::fs::write(&path, serde_json::to_vec(&[&decision.id])?)?;
    let accepted = f.execute(confirmed)?;
    assert!(accepted.breaking);
    assert_eq!(accepted.counters.written, 0);
    raw.execute(
        "INSERT INTO BATCHES VALUES ('raw.EVENTS',3,1,4,'delta',0,3,'[1]',0,?)",
        [hash(&[])],
    )?;
    assert_eq!(
        bound(&f, plan.clone())?.schema_changes[0].decision,
        SchemaDecision::Stop
    );
    std::fs::remove_file(path)?;
    raw.execute(
        "UPDATE SCHEMAS SET input_table='live' WHERE schema_version=4",
        [],
    )?;
    assert!(f
        .discover(plan)
        .unwrap_err()
        .to_string()
        .contains("accepted manifest"));
    Ok(())
}

#[test]
fn competing_state_executions_share_one_receipt_and_first_batch() -> Result<()> {
    let (f, plan) = fixture()?;
    let raw = f.source()?;
    raw.execute_batch(
        "INSERT INTO LIVE VALUES(42,2,1,10),(50,2,2,10),(50,2,2,10);
         INSERT INTO GONE VALUES(3,3,10);",
    )?;
    raw.execute(
        "INSERT INTO BATCHES VALUES
         ('raw.EVENTS',2,1,4,'delta',0,2,'[1]',3,?1),
         ('raw.EVENTS',3,0,8,'delta',0,3,'[0]',1,?2)",
        [
            hash(&[&[42, 2, 10, 1], &[50, 2, 10, 2], &[50, 2, 10, 2]]),
            hash(&[&[3, 10, 3]]),
        ],
    )?;
    let prepared = bound(&f, plan.clone())?;
    raw.execute(
        "INSERT INTO BATCHES VALUES ('raw.EVENTS',4,1,4,'delta',0,4,'[1]',0,?)",
        [hash(&[])],
    )?;
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|s| {
        let run = || {
            barrier.wait();
            f.execute(prepared.clone()).unwrap()
        };
        let a = s.spawn(run);
        let b = s.spawn(run);
        let receipt = a.join().unwrap();
        assert_eq!(receipt, b.join().unwrap());
        assert_eq!(receipt.positions[0].version, 3);
        assert_eq!(
            (receipt.counters.operations, receipt.counters.inserted),
            (5, 3)
        );
    });
    let count: (i64, i64, i64) = f.current()?.query_row(
        "SELECT (SELECT count(*) FROM _tq_publications),
                (SELECT count(*) FROM T WHERE revision=FIRST_ID),
                (SELECT count(*) FROM T_CHANGES WHERE version=1)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert_eq!(count, (1, 3, 3));
    let tail = f.execute(bound(&f, plan)?)?;
    assert_eq!(tail.positions[0].version, 4);
    assert_eq!(tail.counters.written, 0);
    Ok(())
}
