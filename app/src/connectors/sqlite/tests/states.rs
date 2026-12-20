//! This fixture supplies small independent patch jobs. End-to-end tests
//! exercise the compiler's state validation and normalization separately.
use super::*;
use sha2::{Digest, Sha256};

mod adoption;
mod approvals;
mod deliveries;
mod publication;
mod tuple;

// Every column of this fixture is an INTEGER. Include the service column
// in canonical name order ([V,] _batch_id, id, revision), not declaration order.
fn combined(parts: &[String]) -> String {
    format!("{:x}", Sha256::digest(parts.concat()))
}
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
CREATE TABLE BATCHES(source,batch_id,breaking,published_at,rows,content_hash,PRIMARY KEY(source,batch_id));
CREATE TABLE _TQ_DRAFTS AS SELECT * FROM BATCHES WHERE 0;
CREATE UNIQUE INDEX draft_key ON _TQ_DRAFTS(source,batch_id);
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
        "INSERT INTO _TQ_DRAFTS VALUES
('raw.EVENTS',1,0,'2026-01-01T00:00:00.000000007Z',1,?1)",
        [combined(&[hash(&[&[42, 1, 10, 1]])])],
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
    jobs.extend(JobRole::PAIR_CHECKS.into_iter().map(|role| Job {
        id: format!("pair-{id}-{role:?}"),
        role,
        sql: "SELECT 1 AS empty WHERE 0".into(),
    }));
    jobs.push(Job {
        id: format!("patch{id}"),
        role: JobRole::Patch { batch: Some(id) },
        sql: format!(
            "SELECT 0 AS was_present, 1 AS is_present, {fields} FROM temp.{source} r WHERE 1"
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
        "DELETE FROM _TQ_DRAFTS",
        "UPDATE _TQ_DRAFTS SET breaking=3",
        "UPDATE _TQ_DRAFTS SET batch_id=2",
        "ALTER TABLE BATCHES ADD COLUMN extra TEXT",
        "UPDATE _TQ_DRAFTS SET rows=2",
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
                },
                Default::default(),
                discovery::states::Input::Standalone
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
        raw.execute("UPDATE _TQ_DRAFTS SET rows=0, content_hash=?", [hash(&[])])?;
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
fn admission_neither_creates_nor_uses_a_legacy_key_image() -> Result<()> {
    let (f, plan) = fixture()?;
    f.execute(bound(&f, plan.clone())?)?;
    let db = f.current()?;
    db.execute_batch(
        "CREATE TABLE T__typeql_keys(id INTEGER PRIMARY KEY);
         INSERT INTO T__typeql_keys VALUES(99);",
    )?;
    let raw = f.source()?;
    raw.execute_batch("INSERT INTO LIVE VALUES(50,2,2,10)")?;
    raw.execute(
        "INSERT INTO _TQ_DRAFTS VALUES ('raw.EVENTS',2,0,2,1,?)",
        [combined(&[hash(&[&[50, 2, 10, 2]])])],
    )?;
    let next = bound(&f, plan)?;
    f.execute(next)?;
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM T", [], |row| row.get::<_, usize>(0))?,
        2
    );
    let legacy: (i64, i64) =
        db.query_row("SELECT COUNT(*), MAX(id) FROM T__typeql_keys", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    assert_eq!(legacy, (1, 99));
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
        "INSERT INTO _TQ_DRAFTS VALUES
('raw.EVENTS',2,1,123,4,?1)",
        [combined(&[
            hash(&[&[42, 2, 10, 1], &[12, 2, 11, 7], &[12, 2, 11, 7]]),
            hash(&[&[2, 11, 8]]),
        ])],
    )?;
    let db = connection()?;
    db.execute("ATTACH ? AS raw", [read_only(f.0.raw.as_ref().unwrap())?])?;
    db.execute_batch("ATTACH ':memory:' AS dwh")?;
    let cut = pins::discover(&db, &plan, &f.0, now()?.as_secs())?;
    let raw_input = &cut.intervals[0];
    assert_eq!(raw_input.batches[0].published_at_nanos, 7);
    assert_eq!(raw_input.batches[1].rows, 4);
    assert!(raw_input.breaking);
    let d = &plan.definition;
    super::super::states::prepare(&db, &plan, d.history.as_ref().unwrap(), &cut)?;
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
fn competing_state_executions_share_one_receipt_and_delivering_batch() -> Result<()> {
    let (f, plan) = fixture()?;
    let raw = f.source()?;
    raw.execute_batch(
        "INSERT INTO LIVE VALUES(50,2,2,10);
         INSERT INTO GONE VALUES(3,3,10);",
    )?;
    raw.execute(
        "INSERT INTO _TQ_DRAFTS VALUES
('raw.EVENTS',2,0,2,1,?1),('raw.EVENTS',3,0,3,1,?2)",
        [
            combined(&[hash(&[&[50, 2, 10, 2]])]),
            combined(&[hash(&[&[3, 10, 3]])]),
        ],
    )?;
    let prepared = bound(&f, plan.clone())?;
    raw.execute(
        "INSERT INTO _TQ_DRAFTS VALUES ('raw.EVENTS',4,0,4,0,?)",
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
            (3, 3)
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
