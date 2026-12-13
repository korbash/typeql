use super::*;

// Exercise the real two-process boundary (a new SQLite connection per call).
// SQL here is a small independent fixture for the transport of typed patches.
struct Fixture(Settings);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0.path);
        let _ = std::fs::remove_file(self.0.raw.as_ref().unwrap());
    }
}

fn address(database: &str, name: &str) -> Address {
    Address {
        database: database.into(),
        table: name.into(),
    }
}

fn slot(name: &str) -> Slot {
    Slot {
        name: name.into(),
        ty: "int".into(),
        nullable: name != "ID",
        formula: name.into(),
    }
}

impl Fixture {
    fn new() -> Result<Self> {
        let id = uuid::Uuid::new_v4().simple();
        let base = env::temp_dir();
        let s = Settings {
            path: base.join(format!("typeql-{id}.db")),
            raw: Some(base.join(format!("typeql-{id}-raw.db"))),
            registry: address("raw", "BATCHES"),
            scope: AccessScope {
                connection: "fixture".into(),
                role: "writer".into(),
                policy: "all".into(),
            },
            fail: None,
        };
        let f = Self(s);
        f.source()?.execute_batch(
            "CREATE TABLE BATCHES(source,batch_id,kind,breaking,rows,published_at);
             CREATE TABLE EVENTS(_batch_id,_seq,_op,ID,V);
             INSERT INTO EVENTS VALUES(1,1,'update',1,NULL);
             INSERT INTO BATCHES VALUES('raw.EVENTS',1,'snapshot',0,1,1);",
        )?;
        Ok(f)
    }
    fn source(&self) -> Result<Connection> {
        Ok(Connection::open(self.0.raw.as_ref().unwrap())?)
    }
    fn current(&self) -> Result<Connection> {
        Ok(Connection::open(&self.0.path)?)
    }
    fn plan(&self) -> RefreshPlan {
        let input = address("raw", "EVENTS");
        let target = "shop.T".to_owned();
        let mut p = RefreshPlan {
            version: VERSION,
            plan_id: String::new(),
            compiler: "test".into(),
            request: RefreshRequest {
                target: target.clone(),
                scope: Some(self.0.scope.clone()),
                dialect: "sqlite".into(),
                full: false,
                reset: false,
                discovery: None,
            },
            definition: Definition {
                target,
                address: address("dwh", "T"),
                key: vec!["ID".into()],
                domain: "test".into(),
                slots: vec![slot("ID"), slot("V")],
                contract: "test".into(),
                input: Some(input.clone()),
                mode: Mode::Ingest,
                every: None,
                max_lag: None,
            },
            mode: Mode::Ingest,
            action: Action::Ingest,
            reads: vec![input],
            check_reads: vec![],
            migration: Migration::default(),
            schedule: None,
            jobs: vec![],
            diagnostics: vec![],
            estimates: Estimates::default(),
        };
        p.seal();
        p
    }
    fn discover(&self, mut plan: RefreshPlan) -> Result<Discovery> {
        plan.seal();
        let AdapterResponse::Discovered(d) = self.0.run(AdapterRequest::Discover(plan))? else {
            panic!()
        };
        Ok(d)
    }
    fn bound(&self) -> Result<RefreshPlan> {
        let mut p = self.plan();
        let d = self.discover(p.clone())?;
        for batch in &d.intervals[0].batches {
            let b = batch.batch_id;
            p.jobs.push(Job {
                id: format!("check{b}"),
                role: JobRole::Check,
                sql: format!("SELECT _batch_id,ID,V FROM raw.EVENTS WHERE _batch_id={b} AND V<0"),
            });
            p.jobs.push(Job{id:format!("patch{b}"),role:JobRole::Patch{batch:Some(b)},sql:format!(
                "SELECT t.ID IS NOT NULL AS was_present,1 AS is_present,
                   t.ID AS old_ID,e.ID AS new_ID,t.ID IS NULL AS changed_ID,1 AS write_ID,
                   t.V AS old_V,e.V AS new_V,t.ID IS NULL OR t.V IS NOT e.V AS changed_V,1 AS write_V
                 FROM raw.EVENTS e LEFT JOIN temp._tq_old t ON t.ID=e.ID
                 WHERE e._batch_id={b} AND (t.ID IS NULL OR t.V IS NOT e.V)")});
        }
        if p.jobs.is_empty() {
            p.action = Action::Verify
        }
        p.request.discovery = Some(d);
        p.seal();
        Ok(p)
    }
    fn execute(&self, plan: RefreshPlan) -> Result<RefreshReceipt> {
        let AdapterResponse::Published(r) = self.0.run(AdapterRequest::Execute(plan))? else {
            panic!()
        };
        Ok(r)
    }
    fn append(&self, batch: i64, v: Option<i64>) -> Result<()> {
        let db = self.source()?;
        db.execute(
            "INSERT INTO EVENTS VALUES(?,1,'update',1,?)",
            params![batch, v],
        )?;
        db.execute(
            "INSERT INTO BATCHES VALUES('raw.EVENTS',?,'delta',0,1,?)",
            [batch, batch],
        )?;
        Ok(())
    }
}

#[test]
fn crash_replay_and_timestamp_preservation() -> Result<()> {
    let f = Fixture::new()?;
    let first = f.bound()?;
    assert!(
        !f.0.path.exists(),
        "read-only discovery created the destination"
    );
    for phase in [
        "before_prepare",
        "during_prepare",
        "before_commit",
        "after_commit",
    ] {
        let mut failed = f.0.clone();
        failed.fail = Some(phase.to_owned());
        let err = failed
            .run(AdapterRequest::Execute(first.clone()))
            .unwrap_err();
        assert!(err.to_string().contains(phase), "{err}");
        let tables: i64 = f.current()?.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name IN ('T','T_CHANGES','_tq_runs')",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(tables, if phase == "after_commit" { 3 } else { 0 });
    }
    let r = f.execute(first.clone())?;
    let mut offline = f.0.clone();
    offline.raw = None;
    assert_eq!(
        AdapterResponse::Published(r.clone()),
        offline.run(AdapterRequest::Execute(first.clone()))?
    );
    assert_eq!(r, f.execute(first)?);
    let stamp = || -> Result<i64> {
        Ok(f.current()?
            .query_row("SELECT updated_at FROM T", [], |r| r.get(0))?)
    };
    let t = stamp()?;
    f.append(2, Some(42))?;
    f.append(3, None)?;
    let composed = f.execute(f.bound()?)?;
    assert_eq!(
        (composed.counters.operations, composed.counters.written),
        (2, 0)
    );
    assert_eq!(composed.positions[0].version, 3);
    assert_eq!(composed.publication.version, 2);
    assert_eq!(stamp()?, t);
    let verify = f.execute(f.bound()?)?;
    assert_eq!(verify.publication, composed.publication);
    assert_eq!(stamp()?, t);
    let counts: (i64, i64, i64) = f.current()?.query_row(
        "SELECT (SELECT count(*) FROM _tq_batches),(SELECT count(*) FROM _tq_publications),
                (SELECT count(*) FROM T_CHANGES)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert_eq!(counts, (3, 2, 1));
    Ok(())
}

#[test]
fn concurrent_requests_commit_one_publication() -> Result<()> {
    let f = Fixture::new()?;
    let plan = f.bound()?;
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|s| {
        let run = || {
            barrier.wait();
            f.execute(plan.clone()).unwrap()
        };
        let a = s.spawn(run);
        let b = s.spawn(run);
        assert_eq!(a.join().unwrap(), b.join().unwrap());
    });
    let count: i64 = f
        .current()?
        .query_row("SELECT count(*) FROM _tq_publications", [], |r| r.get(0))?;
    assert_eq!(count, 1);
    Ok(())
}

#[test]
fn stale_input_and_intermediate_violation_never_advance() -> Result<()> {
    let f = Fixture::new()?;
    f.execute(f.bound()?)?;
    f.append(2, Some(3))?;
    let stale = f.bound()?;
    f.source()?
        .execute("UPDATE EVENTS SET V=-1 WHERE _batch_id=2", [])?;
    assert!(f.execute(stale).unwrap_err().to_string().contains("stale"));
    f.append(3, Some(3))?;
    let err = f.execute(f.bound()?).unwrap_err();
    assert!(err.to_string().contains("check2"));
    assert_eq!(
        f.bound()?
            .request
            .discovery
            .unwrap()
            .previous
            .unwrap()
            .publication
            .version,
        1
    );
    f.source()?
        .execute("UPDATE EVENTS SET V=1 WHERE _batch_id=1", [])?;
    assert!(f.bound().unwrap_err().to_string().contains("fingerprint"));
    Ok(())
}

#[test]
fn old_cut_uses_first_before_even_when_the_value_was_null() -> Result<()> {
    let f = Fixture::new()?;
    let first = f.execute(f.bound()?)?;
    f.append(2, Some(5))?;
    f.execute(f.bound()?)?;
    f.append(3, Some(7))?;
    let last = f.execute(f.bound()?)?;
    let db = Connection::open_in_memory()?;
    db.execute("ATTACH ? AS dwh", [f.0.path.to_str().unwrap()])?;
    let interval = pins::managed(&db, last, Some(first.publication), now()?.as_secs())?;
    assert!(interval.history);
    storage::prior_input(&db, &interval)?;
    let values: (Option<i64>, i64) = db.query_row(
        "SELECT o.V,t.V FROM temp._tq_before_dwh_T o JOIN dwh.T t USING(ID)
             JOIN temp._tq_changed_dwh_T k USING(ID)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(values, (None, 7));
    Ok(())
}

// Keep this fixture deliberately small. It isolates the adapter's physical
// backfill, full rewrite and generation switch from core's formula planner.
fn derived(f: &Fixture, action: Action, added: bool) -> Result<RefreshPlan> {
    let mut p = f.plan();
    p.request.target = "shop.D".into();
    p.request.full = matches!(action, Action::Full | Action::Reset);
    p.definition.target = p.request.target.clone();
    p.definition.address.table = "D".into();
    p.definition.input = None;
    p.definition.mode = Mode::Incremental;
    p.mode = p.definition.mode;
    p.reads = vec![address("dwh", "T")];
    p.action = action;
    if added {
        p.definition.slots.push(slot("EXTRA"));
    }
    let bound = f.discover(p.clone())?;
    let old_has_extra = action != Action::Reset
        && bound
            .previous
            .as_ref()
            .is_some_and(|r| r.definition.slots.iter().any(|s| s.name == "EXTRA"));
    let old_extra = if old_has_extra { "o.EXTRA" } else { "NULL" };
    let extra = if added {
        format!(", {old_extra} AS old_EXTRA,42 AS new_EXTRA,o.ID IS NULL AS changed_EXTRA,1 AS write_EXTRA")
    } else {
        String::new()
    };
    if added && !old_has_extra && action == Action::Incremental {
        p.migration.added.push("EXTRA".into());
        p.migration.backfill.push("EXTRA".into());
    }
    let from = if action == Action::Incremental {
        p.jobs.push(Job {
            id: "domain".into(),
            role: JobRole::Candidates { slot: None },
            sql: "SELECT ID FROM dwh.T".into(),
        });
        p.jobs.push(Job {
            id: "extras".into(),
            role: JobRole::Candidates {
                slot: Some("EXTRA".into()),
            },
            sql: "SELECT ID FROM temp._tq_candidates".into(),
        });
        "dwh.T t JOIN temp._tq_candidates_EXTRA USING(ID)"
    } else {
        "dwh.T t"
    };
    p.jobs.push(Job {
        id: "derived".into(),
        role: JobRole::Patch { batch: None },
        sql: format!(
            "SELECT o.ID IS NOT NULL AS was_present,1 AS is_present,
          o.ID AS old_ID,t.ID AS new_ID,o.ID IS NULL AS changed_ID,1 AS write_ID,
          o.V AS old_V,t.V AS new_V,o.ID IS NULL OR o.V IS NOT t.V AS changed_V,1 AS write_V
          {extra} FROM {from} LEFT JOIN temp._tq_old o ON o.ID=t.ID"
        ),
    });
    p.request.discovery = Some(bound);
    p.seal();
    Ok(p)
}

#[test]
fn migration_rolls_back_backfills_and_archives_the_old_generation() -> Result<()> {
    let f = Fixture::new()?;
    f.execute(f.bound()?)?;
    let initial = f.execute(derived(&f, Action::Initial, false)?)?;
    let mut failed = f.0.clone();
    failed.fail = Some("before_commit".into());
    let backfill = derived(&f, Action::Incremental, true)?;
    let err = failed
        .run(AdapterRequest::Execute(backfill.clone()))
        .unwrap_err();
    assert!(err.to_string().contains("before_commit"), "{err}");
    assert!(f.current()?.prepare("SELECT EXTRA FROM D").is_err());
    let migrated = f.execute(backfill)?;
    assert_eq!(
        (migrated.counters.written, migrated.counters.updated),
        (1, 0)
    );
    let value: i64 = f
        .current()?
        .query_row("SELECT EXTRA FROM D", [], |r| r.get(0))?;
    assert_eq!(value, 42);
    let full = derived(&f, Action::Full, true)?;
    let completed = f.execute(full.clone())?;
    assert_eq!(completed, f.execute(full)?);
    let another = f.execute(derived(&f, Action::Full, true)?)?;
    assert_eq!(
        completed.publication.version + 1,
        another.publication.version
    );
    assert_eq!(another.counters.written, 1);
    let n: i64 = f
        .current()?
        .query_row("SELECT count(*) FROM D_CHANGES", [], |r| r.get(0))?;
    assert_eq!(n, 1);
    let reset = f.execute(derived(&f, Action::Reset, false)?)?;
    assert_ne!(reset.publication.generation, initial.publication.generation);
    assert_eq!(reset.publication.version, 1);
    let archived = quote(&format!("_tq_archive_{}", initial.publication.generation));
    let n: i64 = f
        .current()?
        .query_row(&format!("SELECT EXTRA FROM {archived}"), [], |r| r.get(0))?;
    assert_eq!(n, 42);
    Ok(())
}

#[test]
fn common_ancestor_and_lost_history_are_checked_before_running() -> Result<()> {
    let f = Fixture::new()?;
    let first = f.execute(f.bound()?)?;
    f.execute(derived(&f, Action::Initial, false)?)?;
    f.append(2, Some(3))?;
    let last = f.execute(f.bound()?)?;
    let mut p = f.plan();
    p.definition.input = None;
    p.definition.address.table = "E".into();
    p.definition.target = "shop.E".into();
    p.request.target = "shop.E".into();
    p.mode = Mode::Incremental;
    p.definition.mode = p.mode;
    p.reads = vec![address("dwh", "T"), address("dwh", "D")];
    p.action = Action::Initial;
    assert!(f.discover(p).unwrap_err().to_string().contains("lineage"));
    f.current()?
        .execute("DELETE FROM T_CHANGES WHERE version=2", [])?;
    let db = Connection::open_in_memory()?;
    db.execute("ATTACH ? AS dwh", [f.0.path.to_str().unwrap()])?;
    assert!(!pins::managed(&db, last, Some(first.publication), now()?.as_secs())?.history);
    Ok(())
}

#[test]
fn nullable_key_components_are_unique_and_quoted() -> Result<()> {
    let f = Fixture::new()?;
    let mut d = f.plan().definition;
    d.address.table = "table \"quoted\"".into();
    d.key.push("V".into());
    let db = Connection::open_in_memory()?;
    db.execute("ATTACH ':memory:' AS dwh", [])?;
    storage::prepare(&db, &d, None, Action::Initial)?;
    let insert = format!(
        "INSERT INTO {} (ID,V,updated_at) VALUES (1,?,0)",
        table(&d.address)
    );
    db.execute(&insert, [None::<i64>])?;
    assert!(db.execute(&insert, [None::<i64>]).is_err());
    db.execute(&insert, [0])?;
    Ok(())
}

#[test]
fn old_cut_cancels_round_trip_for_independent_consumers() -> Result<()> {
    let f = Fixture::new()?;
    let first = f.execute(f.bound()?)?;
    f.append(2, Some(56))?;
    let middle = f.execute(f.bound()?)?;
    f.append(3, None)?;
    let last = f.execute(f.bound()?)?;
    for (consumer, expected) in [(first, 0), (middle, 1)] {
        let db = Connection::open_in_memory()?;
        db.execute("ATTACH ? AS dwh", [f.0.path.to_str().unwrap()])?;
        let i = pins::managed(
            &db,
            last.clone(),
            Some(consumer.publication),
            now()?.as_secs(),
        )?;
        storage::prior_input(&db, &i)?;
        let rows: i64 = db.query_row("SELECT count(*) FROM temp._tq_changed_dwh_T", [], |r| {
            r.get(0)
        })?;
        assert_eq!(rows, expected);
    }
    Ok(())
}
