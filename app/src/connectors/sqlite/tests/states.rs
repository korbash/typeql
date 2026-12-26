//! This fixture supplies small independent patch jobs. End-to-end tests
//! exercise the compiler's state validation and normalization separately.
use super::*;

mod adoption;
mod deliveries;
mod families;
mod publication;
mod tuple;

fn fixture() -> Result<(Fixture, RefreshPlan)> {
    let f = Fixture::new()?;
    let db = f.source()?;
    db.execute_batch(r#"
CREATE TABLE BATCHES(source,batch_id,breaking,published_at,rows,PRIMARY KEY(source,batch_id));
CREATE TABLE _TQ_DRAFTS AS SELECT * FROM BATCHES WHERE 0;
CREATE UNIQUE INDEX draft_key ON _TQ_DRAFTS(source,batch_id);
CREATE TABLE EVENTS(_batch_id INTEGER NOT NULL, id INTEGER NOT NULL, revision INTEGER NOT NULL,
    version INTEGER NOT NULL, params JSON);
INSERT INTO EVENTS VALUES(1,10,1,1,'{"v":42}');
INSERT INTO _TQ_DRAFTS VALUES('raw.EVENTS',1,0,'2026-01-01T00:00:00.000000007Z',1);
    "#)?;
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
        family: false,
        targets: Vec::new(),
        identity: "events".into(),
        key: vec!["id".into()],
        revision: "revision".into(),
        version: "VER".into(),
        generation: "GEN".into(),
        batch_id: "FIRST_ID".into(),
        branches: BTreeMap::from([
            (DELETED, BTreeMap::new()),
            (1, BTreeMap::from([("V".into(), false)])),
        ]),
        branch_formulas: BTreeMap::from([
            (DELETED, BTreeMap::new()),
            (1, BTreeMap::from([("V".into(), "value".into())])),
        ]),
        decoding: "in declaration order".into(),
    });
    plan.seal();
    Ok((f, plan))
}

fn bound(f: &Fixture, plan: RefreshPlan) -> Result<RefreshPlan> {
    let d = f.discover(plan.clone())?;
    bind(plan, d)
}

/// The decoder of this one format. Copies of a slot end in `_COPY`.
fn decoded(d: &Definition, id: u64, generation: &str) -> String {
    let fields = d
        .slots
        .iter()
        .map(|s| {
            let value = match s.name.trim_end_matches("_COPY") {
                "V" => "json_extract(params,'$.v')".to_owned(),
                "FIRST_ID" => "_batch_id".into(),
                "GEN" => format!("'{generation}'"),
                "VER" => format!("nullif(version,{DELETED})"),
                name => quote(name),
            };
            format!("{value} AS {}", quote(&s.name))
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "SELECT _batch_id, NULL AS _tq_problem, version AS _tq_label, {fields}
         FROM raw.EVENTS WHERE _batch_id={id}"
    )
}

fn delivery_jobs(plan: &RefreshPlan, id: u64, generation: &str) -> Vec<Job> {
    let mut jobs = vec![Job {
        id: format!("decode{id}"),
        role: JobRole::Decode { batch: id },
        sql: decoded(&plan.definition, id, generation),
    }];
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
    for batch in &d.intervals[0].batches {
        let id = batch.batch_id;
        plan.jobs.extend(delivery_jobs(&plan, id, &d.intervals[0].to.generation));
    }
    if plan.jobs.is_empty() {
        plan.action = Action::Verify;
    }
    plan.request.discovery = Some(d);
    plan.seal();
    Ok(plan)
}

#[test]
fn discovery_checks_the_registry_and_the_shape_of_the_input() -> Result<()> {
    for sql in [
        "DELETE FROM _TQ_DRAFTS",
        "UPDATE _TQ_DRAFTS SET breaking=3",
        "UPDATE _TQ_DRAFTS SET batch_id=2",
        "UPDATE _TQ_DRAFTS SET rows=-1",
        "UPDATE _TQ_DRAFTS SET published_at='2026-01-01T00:00:00.1234567891Z'",
        "UPDATE _TQ_DRAFTS SET published_at='2016-12-31T23:59:60Z'",
        "ALTER TABLE BATCHES ADD COLUMN content_hash TEXT",
        "ALTER TABLE EVENTS DROP COLUMN params",
        "ALTER TABLE EVENTS RENAME COLUMN params TO PARAMS",
        "ALTER TABLE EVENTS RENAME COLUMN id TO ID",
        "ALTER TABLE EVENTS RENAME COLUMN revision TO REVISION",
        "ALTER TABLE EVENTS RENAME TO OLD; CREATE VIEW EVENTS AS SELECT * FROM OLD",
    ] {
        let (f, plan) = fixture()?;
        f.source()?.execute_batch(sql)?;
        assert!(f.discover(plan).is_err(), "{sql}");
        assert!(!f.0.path.exists());
    }
    Ok(())
}

#[test]
fn family_discovery_needs_no_loader_version_and_misfits_have_no_label() -> Result<()> {
    let (f, mut plan) = fixture()?;
    let raw = f.source()?;
    raw.execute_batch(
        "DROP TABLE EVENTS;
         CREATE TABLE EVENTS(_batch_id INTEGER NOT NULL, id INTEGER NOT NULL,
                             revision INTEGER NOT NULL, params JSON NOT NULL);
         INSERT INTO EVENTS VALUES(1,10,1,'{}');",
    )?;
    assert!(f.discover(plan.clone()).is_err());
    let d = &mut plan.definition;
    let h = d.history.as_mut().unwrap();
    h.family = true;
    h.branches.remove(&DELETED);
    h.branch_formulas.remove(&DELETED);
    d.slots.iter_mut().find(|s| s.name == "VER").unwrap().nullable = false;
    plan.seal();
    f.discover(plan.clone())?;

    let d = &plan.definition;
    for (column, expected) in [("NULL", None), ("-1", Some(-1)), ("-4", Some(-4))] {
        let query = format!("SELECT 'missing V' violation, 10 new_id, 1 new_revision, {column} new_VER");
        let error = jobs::check_row(&raw, "test", &query, &d.key, Some(d)).unwrap_err();
        let row = &error.downcast_ref::<jobs::FailedCheck>().unwrap().violation;
        assert_eq!(row.version, expected);
    }
    Ok(())
}

#[test]
fn an_input_requires_exact_not_null_columns_even_without_rows() -> Result<()> {
    const COLUMNS: [&str; 5] = [
        "_batch_id INTEGER NOT NULL",
        "id INTEGER NOT NULL",
        "revision INTEGER NOT NULL",
        "version INTEGER NOT NULL",
        "params JSON",
    ];
    for changed in [
        "_batch_id INTEGER",
        "id INTEGER",
        "id TEXT NOT NULL",
        "revision INTEGER",
        "version INTEGER",
        "version TEXT NOT NULL",
        "params INTEGER",
    ] {
        let (f, plan) = fixture()?;
        let name = changed.split(' ').next().unwrap();
        let columns = COLUMNS.map(|c| if c.starts_with(name) { changed } else { c });
        f.source()?.execute_batch(&format!(
            "DROP TABLE EVENTS; CREATE TABLE EVENTS({}); UPDATE _TQ_DRAFTS SET rows=0",
            columns.join(",")
        ))?;
        let error = f.discover(plan).unwrap_err().to_string();
        assert!(error.contains(name), "{changed}: {error}");
        assert!(!f.0.path.exists());
    }
    Ok(())
}

#[test]
fn an_empty_history_still_requires_both_declared_not_null_constraints() -> Result<()> {
    for name in ["id", "revision"] {
        let (f, plan) = fixture()?;
        let raw = f.source()?;
        raw.execute_batch("DELETE FROM EVENTS; UPDATE _TQ_DRAFTS SET rows=0")?;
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
    raw.execute_batch(
        "INSERT INTO EVENTS VALUES(2,10,2,1,'{\"v\":50}');
         INSERT INTO _TQ_DRAFTS VALUES ('raw.EVENTS',2,0,2,1);",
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
fn a_decoded_delivery_keeps_duplicates_and_every_slot() -> Result<()> {
    let (f, mut plan) = fixture()?;
    for mut duplicate in plan.definition.slots.clone() {
        if duplicate.name != "V" {
            duplicate.name.push_str("_COPY");
            plan.definition.slots.push(duplicate);
        }
    }
    plan.seal();
    f.source()?.execute_batch(
        "INSERT INTO EVENTS VALUES(2,11,7,1,'{\"v\":12}'),(2,10,1,1,'{\"v\":42}'),
            (2,11,7,1,'{\"v\":12}'),(2,11,8,-1,NULL);
         INSERT INTO _TQ_DRAFTS VALUES('raw.EVENTS',2,1,123,4);",
    )?;
    let db = connection()?;
    db.execute("ATTACH ? AS raw", [read_only(f.0.raw.as_ref().unwrap())?])?;
    db.execute_batch("ATTACH ':memory:' AS dwh")?;
    let cut = pins::discover(&db, &plan, &f.0, now()?.as_secs())?;
    let input = cut.intervals[0].clone();
    assert_eq!(input.batches[0].published_at_nanos, 7);
    assert_eq!(input.batches[1].rows, 4);
    assert!(input.breaking);
    plan.jobs = vec![Job {
        id: "decode".into(),
        role: JobRole::Decode { batch: 2 },
        sql: decoded(&plan.definition, 2, &input.to.generation),
    }];
    let results = super::super::jobs::run(&db, &plan, &cut, &f.0, &mut Vec::new())?;
    assert_eq!(results[0].rows, 4);
    let delivery = quote(&Stage::Delivery(2).name());
    let rows = db.query_row(
        &format!(
            "SELECT count(*) FROM temp.{delivery} WHERE GEN=? AND FIRST_ID=2 AND _batch_id=2
          AND id_COPY IS id AND revision_COPY IS revision AND VER_COPY IS VER
          AND FIRST_ID_COPY IS FIRST_ID AND GEN_COPY IS GEN
          AND ((VER IS NULL AND V IS NULL AND revision=8) OR (VER=1 AND V IS NOT NULL))"
        ),
        [&input.to.generation],
        |r| r.get::<_, u64>(0),
    )?;
    assert_eq!(rows, 4);
    Ok(())
}

#[test]
fn a_delivery_must_have_the_registered_number_of_rows() -> Result<()> {
    for registered in [0, 2] {
        let (f, plan) = fixture()?;
        f.source()?
            .execute("UPDATE _TQ_DRAFTS SET rows=?", [registered])?;
        assert!(f.execute(bound(&f, plan)?).is_err());
        assert!(!f.0.path.exists() || !storage::exists(&f.current()?, "main", "T")?);
    }
    Ok(())
}

#[test]
fn competing_state_executions_share_one_receipt_and_delivering_batch() -> Result<()> {
    let (f, plan) = fixture()?;
    let raw = f.source()?;
    raw.execute_batch(
        "INSERT INTO EVENTS VALUES(2,10,2,1,'{\"v\":50}'),(3,10,3,-1,NULL);
         INSERT INTO _TQ_DRAFTS VALUES('raw.EVENTS',2,0,2,1),('raw.EVENTS',3,0,3,1);",
    )?;
    let prepared = bound(&f, plan.clone())?;
    raw.execute_batch("INSERT INTO _TQ_DRAFTS VALUES ('raw.EVENTS',4,0,4,0)")?;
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
