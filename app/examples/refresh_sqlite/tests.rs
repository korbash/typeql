use super::*;

mod approvals;
mod states;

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
            max_batches: MAX_BATCHES,
            paused_at: None,
            approvals: None,
            path: base.join(format!("typeql-{id}.db")),
            raw: Some(base.join(format!("typeql-{id}-raw.db"))),
            registry: address("raw", "BATCHES"),
            scope: AccessScope {
                connection: "fixture".into(),
                role: "writer".into(),
                policy: "all".into(),
            },
            fail: None,
            coordinated: false,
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
                on_schema_change: SchemaPolicy::Compatible,
                refresh_semantics: None,
                fact: None,
                history: None,
                address: address("dwh", "T"),
                key: vec!["ID".into()],
                fixed_key_role: None,
                key_proof: None,
                single_row: None,
                domain: "test".into(),
                slots: vec![slot("ID"), slot("V")],
                contract: "test".into(),
                catalogs: Default::default(),
                input: Some(input.clone()),
                mode: Mode::Ingest,
                every: None,
                max_lag: None,
            },
            mode: Mode::Ingest,
            action: Action::Ingest,
            read_strategy: ReadStrategy::Automatic,
            input_issue: None,
            potential_aliases: vec![],
            schema_changes: vec![],
            reads: vec![input],
            check_reads: vec![],
            check_definitions: vec![],
            read_equations: vec![],
            order_independent: false,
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
        self.bound_for(self.plan())
    }
    fn bound_for(&self, mut p: RefreshPlan) -> Result<RefreshPlan> {
        let d = self.discover(p.clone())?;
        p.schema_changes = p.definition.schema_changes(&d, &p.request.dialect)?;
        for batch in &d.intervals[0].batches {
            let b = batch.batch_id;
            let source = if batch.schema_version.is_some() {
                format!("temp.{}", quote(&Stage::Delivery(b).name()))
            } else {
                "raw.EVENTS".to_owned()
            };
            p.jobs.push(Job {
                id: format!("check{b}"),
                role: JobRole::Check,
                sql: format!("SELECT _batch_id,ID,V FROM {source} WHERE _batch_id={b} AND V<0"),
            });
            p.jobs.push(Job{id:format!("patch{b}"),role:JobRole::Patch{batch:Some(b)},sql:format!(
                "SELECT t.ID IS NOT NULL AS was_present,1 AS is_present,
                   t.ID AS old_ID,e.ID AS new_ID,t.ID IS NULL AS changed_ID,1 AS write_ID,
                   t.V AS old_V,e.V AS new_V,t.ID IS NULL OR t.V IS NOT e.V AS changed_V,1 AS write_V
                 FROM {source} e LEFT JOIN temp._tq_old t ON t.ID=e.ID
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
    for phase in ["before_prepare", "during_prepare", "before_commit"] {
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
        assert_eq!(tables, 0);
    }
    let r = f.execute(first.clone())?;
    let mut offline = f.0.clone();
    offline.raw = None;
    let mut lookup = RecoveryRequest {
        version: VERSION,
        plan_id: first.plan_id.clone(),
        target: first.request.target.clone(),
        scope: offline.scope.clone(),
        dialect: "sqlite".into(),
    };
    assert_eq!(
        AdapterResponse::Recovered {
            plan: Box::new(first.clone()),
            receipt: r.clone()
        },
        offline.run(AdapterRequest::Recover(lookup.clone()))?
    );
    lookup.version = HISTORY_VERSION;
    assert_eq!(
        AdapterResponse::Recovered {
            plan: Box::new(first.clone()),
            receipt: r.clone()
        },
        offline.run(AdapterRequest::Recover(lookup.clone()))?
    );
    // Even an otherwise authorized connection cannot fetch another scope's run.
    let mut other = offline.clone();
    other.scope.role = "other".into();
    lookup.scope = other.scope.clone();
    assert!(other.run(AdapterRequest::Recover(lookup)).is_err());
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
fn oversized_recovery_json_rolls_back_the_publication() -> Result<()> {
    let f = Fixture::new()?;
    f.append(2, Some(2))?;
    let mut plan = f.bound()?;
    let limit = typeql_protocol::protocol::MAX_MESSAGE_BYTES;
    // A one-byte control character needs six bytes in the recovery JSON.
    plan.diagnostics.push("\x01".repeat(limit / 6));
    plan.seal();
    assert!(typeql_protocol::engine::encode(&plan)?.len() < limit);
    let reason = f.execute(plan).unwrap_err().to_string();
    assert!(
        reason.contains("reduce TYPEQL_REFRESH_MAX_BATCHES"),
        "{reason}"
    );
    let db = f.current()?;
    for name in ["T", "T_CHANGES", "_tq_runs", "_tq_heads", "_tq_batches"] {
        assert!(!storage::exists(&db, "main", name)?, "{name}");
    }
    Ok(())
}

#[test]
fn raw_metadata_fits_even_when_the_registry_would_exceed_the_message_limit() -> Result<()> {
    let f = Fixture::new()?;
    f.source()?.execute_batch(
        "WITH RECURSIVE n(i) AS (VALUES(2) UNION ALL SELECT i+1 FROM n WHERE i<120000)
         INSERT INTO BATCHES SELECT 'raw.EVENTS',i,'delta',0,0,i FROM n;",
    )?;
    let d = f.discover(f.plan())?;
    assert_eq!(d.available_through, Some(120000));
    assert_eq!(d.intervals[0].to.version, MAX_BATCHES);
    assert_eq!(d.intervals[0].batches.len() as u64, MAX_BATCHES);
    let bytes = serde_json::to_vec(&AdapterResponse::Discovered(d))?;
    assert!(bytes.len() < typeql_protocol::protocol::MAX_MESSAGE_BYTES);
    Ok(())
}

#[test]
fn raw_prefix_rechecks_only_its_cut_and_rejects_a_losing_writer() -> Result<()> {
    let mut f = Fixture::new()?;
    f.0.max_batches = 1;
    f.append(2, Some(2))?;
    let first = f.bound()?;
    assert_eq!(first.continuation(), Some((1, 2)));
    let cut = first.request.discovery.as_ref().unwrap();
    assert_eq!(cut.intervals[0].lag, Some(cut.now - 1));

    f.0.max_batches = 2;
    let competitor = f.bound()?;
    assert_eq!(competitor.continuation(), None);
    f.append(3, Some(3))?;
    let saved = f.execute(first.clone())?;
    assert_eq!(saved.positions[0].version, 1);
    assert_eq!(saved, f.execute(first)?);
    assert!(f
        .execute(competitor)
        .unwrap_err()
        .to_string()
        .contains("stale"));

    let second = f.bound()?;
    assert_eq!(second.continuation(), None);
    f.append(4, Some(4))?;
    assert_eq!(f.execute(second)?.positions[0].version, 3);
    let last = f.bound()?;
    f.source()?
        .execute("UPDATE EVENTS SET V=99 WHERE _batch_id=4", [])?;
    assert!(f.execute(last).unwrap_err().to_string().contains("stale"));
    assert_eq!(f.execute(f.bound()?)?.positions[0].version, 4);

    let verify = f.bound()?;
    assert_eq!(verify.action, Action::Verify);
    f.append(5, Some(5))?;
    assert!(f.execute(verify).unwrap_err().to_string().contains("stale"));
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
fn future_delivery_and_clock_rollback_never_prove_zero_lag() -> Result<()> {
    let future = Fixture::new()?;
    future.source()?.execute(
        "UPDATE BATCHES SET published_at=?",
        [now()?.as_secs() + 3600],
    )?;
    let discovery = future.discover(future.plan())?;
    assert_eq!(discovery.intervals[0].lag, None);

    let f = Fixture::new()?;
    let plan = f.bound()?;
    let bound = plan.request.discovery.as_ref().unwrap();
    let time = bound.now;
    let observed = bound.intervals[0].lag.unwrap();
    let receipt = f.execute(plan)?;
    let db = Connection::open_in_memory()?;
    db.execute("ATTACH ? AS dwh", [f.0.path.to_str().unwrap()])?;
    let known = pins::managed(&db, receipt.clone(), None, time + 10)?;
    assert_eq!(known.lag, Some(observed + 10));
    let unknown = pins::managed(&db, receipt, None, time - 1)?;
    assert_eq!(unknown.lag, None);
    Ok(())
}

#[test]
fn history_lookup_uses_the_physical_key_within_one_large_version() -> Result<()> {
    use rusqlite::StatementStatus;
    let f = Fixture::new()?;
    let mut d = f.plan().definition;
    d.key.push("V".into());
    let db = Connection::open_in_memory()?;
    db.execute("ATTACH ':memory:' AS dwh", [])?;
    storage::prepare(&db, &d, None, Action::Initial, &BTreeMap::new())?;
    db.execute_batch(
        "WITH RECURSIVE seq(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM seq WHERE i<512)
         INSERT INTO dwh.T_CHANGES(version,was_present,is_present,key_ID,key_V)
         SELECT 2,1,1,i,NULL FROM seq UNION ALL SELECT 3,1,1,i,NULL FROM seq;",
    )?;
    let mut stmt = db.prepare(&storage::first_changes(&d, 1, 3))?;
    let versions = stmt
        .query_map([], |r| r.get::<_, i64>("version"))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    assert_eq!(versions, vec![2; 512]);
    // A version-only lookup inspects at least 512 * 512 entries.
    let steps = stmt.get_status(StatementStatus::VmStep);
    assert!(steps > 0 && steps < 512 * 256, "{steps} VM steps");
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
        for name in ["V", "EXTRA"] {
            p.jobs.push(Job {
                id: format!("slot:{name}"),
                role: JobRole::Candidates {
                    slot: Some(name.into()),
                },
                sql: "SELECT ID FROM temp._tq_candidates".into(),
            });
        }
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
fn copied_bindings_preserve_values_timestamps_and_journal() -> Result<()> {
    let f = Fixture::new()?;
    f.execute(f.bound()?)?;
    f.append(2, Some(5))?;
    let previous = f.execute(f.bound()?)?;
    let db = Connection::open_in_memory()?;
    db.execute("ATTACH ? AS dwh", [f.0.path.to_str().unwrap()])?;
    let evidence = || {
        db.query_row(
            "SELECT updated_at,(SELECT count(*) FROM dwh.T_CHANGES) FROM dwh.T WHERE ID=1",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
    };
    let before = evidence()?;
    let mut d = previous.definition.clone();
    d.slots.push(Slot {
        name: "ANOTHER".into(),
        ..slot("V")
    });
    storage::prepare(
        &db,
        &d,
        Some(&previous),
        Action::Ingest,
        &[("ANOTHER".into(), "V".into())].into(),
    )?;
    let copy: i64 = db.query_row("SELECT ANOTHER FROM dwh.T WHERE ID=1", [], |r| r.get(0))?;
    assert_eq!(copy, 5);
    assert_eq!(before, evidence()?);
    Ok(())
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
    storage::prepare(&db, &d, None, Action::Initial, &BTreeMap::new())?;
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

#[test]
fn wal_can_publish_past_a_read_only_immediate_transaction() -> Result<()> {
    let f = Fixture::new()?;
    let supplier = f.source()?;
    let mode: String = supplier.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
    assert_eq!(mode, "wal");
    let mut db = Connection::open_in_memory()?;
    db.execute("ATTACH ? AS raw", [read_only(f.0.raw.as_deref().unwrap())?])?;
    let count = |db: &Connection| {
        db.query_row("SELECT count(*) FROM raw.BATCHES", [], |r| {
            r.get::<_, u64>(0)
        })
    };
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    assert_eq!(count(&tx)?, 1);
    supplier.execute(
        "INSERT INTO BATCHES VALUES('raw.EVENTS',2,'delta',0,0,2)",
        [],
    )?;
    assert_eq!(count(&tx)?, 1);
    tx.commit()?;
    assert_eq!(count(&db)?, 2);
    Ok(())
}

#[test]
fn only_wal_transition_changes_require_a_pause_at_the_exact_raw_position() -> Result<()> {
    let mut f = Fixture::new()?;
    let first = f.execute(f.bound()?)?;
    let position = &first.positions[0];
    let mut change = f.plan();
    change.definition.contract = "new rules".into();
    let rollback = f.discover(change.clone())?;
    let supplier = f.source()?;
    let mode: String = supplier.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
    assert_eq!(mode, "wal");
    // Neither an ordinary read nor the multi-source delivery assertion
    // provides a pause. The assertion must name the actual supplier cut.
    f.0.coordinated = true;
    assert_eq!(f.bound()?.action, Action::Verify);
    let mut wrong_generation = position.clone();
    wrong_generation.generation.push('x');
    let mut wrong_batch = position.clone();
    wrong_batch.version += 1;
    for wrong in [
        None,
        Some(first.publication.clone()),
        Some(wrong_generation),
        Some(wrong_batch),
    ] {
        f.0.paused_at = wrong;
        let err = f.discover(change.clone()).unwrap_err().to_string();
        assert!(err.contains("TYPEQL_REFRESH_PAUSED_AT"), "{err}");
    }
    f.0.paused_at = Some(position.clone());
    let approved = f.discover(change.clone())?;
    assert_ne!(approved.pin, rollback.pin);
    change.migration.transitions = true;
    change.request.discovery = Some(rollback);
    change.seal();
    assert!(f
        .execute(change.clone())
        .unwrap_err()
        .to_string()
        .contains("stale"));
    change.request.discovery = Some(approved);
    change.seal();
    f.0.paused_at = None;
    let err = f.execute(change.clone()).unwrap_err().to_string();
    assert!(err.contains("TYPEQL_REFRESH_PAUSED_AT"), "{err}");
    f.0.paused_at = Some(position.clone());
    let migrated = f.execute(change)?;
    assert_eq!(migrated.publication.version, 2);
    assert_eq!(migrated.positions, first.positions);
    assert_eq!(migrated.definition.contract, "new rules");
    f.0.paused_at = None;
    f.append(2, Some(4))?;
    // An actual pending delivery must reach the planner's migration barrier.
    assert_eq!(f.discover(f.plan())?.intervals[0].batches[0].batch_id, 2);
    Ok(())
}

#[test]
fn raw_fingerprints_are_shared_but_consumption_positions_are_not() -> Result<()> {
    let mut f = Fixture::new()?;
    let initial = f.bound()?;
    f.execute(initial.clone())?;
    let mut second = f.plan();
    second.request.target = "shop.Other".into();
    second.definition.target = second.request.target.clone();
    second.definition.address.table = "Other".into();
    // The second consumer has yet to ingest its own initial snapshot.
    let cut = f.discover(second.clone())?;
    assert_eq!(cut.intervals[0].from, None);
    assert_eq!(cut.intervals[0].batches.len(), 1);
    f.source()?.execute("UPDATE EVENTS SET V=4", [])?;
    assert!(f
        .discover(second.clone())
        .unwrap_err()
        .to_string()
        .contains("fingerprint"));
    f.source()?.execute("UPDATE EVENTS SET V=NULL", [])?;
    second.jobs = initial.jobs;
    second.request.discovery = Some(cut);
    second.seal();
    f.execute(second.clone())?;
    f.append(2, Some(7))?;
    f.execute(f.bound()?)?;
    second.request.discovery = None;
    second.jobs.clear();
    let cut = f.discover(second)?;
    assert_eq!(cut.intervals[0].from.as_ref().unwrap().version, 1);
    assert_eq!(cut.intervals[0].batches[0].batch_id, 2);
    f.0.max_batches = 1;
    let mut new_reader = f.plan();
    new_reader.request.target = "shop.New".into();
    new_reader.definition.target = new_reader.request.target.clone();
    new_reader.definition.address.table = "New".into();
    assert_eq!(f.discover(new_reader.clone())?.available_through, Some(2));
    f.source()?
        .execute("DELETE FROM BATCHES WHERE batch_id=2", [])?;
    let err = f.discover(new_reader).unwrap_err().to_string();
    assert!(
        err.contains("previously accepted history is missing"),
        "{err}"
    );
    Ok(())
}

#[test]
fn reset_cannot_restart_a_previously_accepted_stream_for_the_same_target() -> Result<()> {
    let f = Fixture::new()?;
    let initial = f.bound()?;
    let first = f.execute(initial.clone())?;
    f.source()?.execute_batch(
        "CREATE TABLE REPLACEMENT AS SELECT * FROM EVENTS;
         INSERT INTO BATCHES VALUES('raw.REPLACEMENT',1,'snapshot',0,1,2);",
    )?;
    let reset = |name| {
        let mut plan = f.plan();
        plan.action = Action::Reset;
        plan.request.reset = true;
        plan.definition.input = Some(address("raw", name));
        plan.reads = vec![address("raw", name)];
        plan
    };
    let mut next = reset("REPLACEMENT");
    next.request.discovery = Some(f.discover(next.clone())?);
    next.jobs = initial.jobs.clone();
    for job in &mut next.jobs {
        job.sql = job.sql.replace("raw.EVENTS", "raw.REPLACEMENT");
    }
    next.seal();
    let second = f.execute(next.clone())?;
    let error = f.discover(reset("EVENTS")).unwrap_err().to_string();
    assert!(error.contains("not yet used by this target"), "{error}");

    // Exact receipt lookup remains valid across generations. Independent
    // consumers can still start from the original immutable snapshot.
    assert_eq!(f.execute(initial)?, first);
    assert_eq!(f.execute(next)?, second);
    let mut other = f.plan();
    other.request.target = "shop.Other".into();
    other.definition.target = other.request.target.clone();
    other.definition.address.table = "Other".into();
    assert_eq!(f.discover(other)?.intervals[0].batches.len(), 1);
    Ok(())
}

#[test]
fn integrity_reads_need_the_applied_definition_and_a_coordinated_delivery() -> Result<()> {
    let mut f = Fixture::new()?;
    let mut p = f.plan();
    let mut related = p.definition.clone();
    related.target = "shop.Other".into();
    related.address.table = "Other".into();
    p.reads.push(related.address.clone());
    p.check_reads
        .push((related.address.clone(), related.slots.clone()));
    p.check_definitions.push(related.clone());
    // An uninitialized referencing table has no references.
    f.discover(p.clone())?;
    f.current()?.execute("CREATE TABLE Other(ID,V)", [])?;
    assert!(f
        .discover(p.clone())
        .unwrap_err()
        .to_string()
        .contains("unowned"));
    f.current()?.execute("DROP TABLE Other", [])?;
    let mut related_plan = f.plan();
    related_plan.request.target = related.target.clone();
    related_plan.definition = related;
    related_plan.request.discovery = Some(f.discover(related_plan.clone())?);
    related_plan.jobs = f.bound()?.jobs;
    related_plan.seal();
    f.execute(related_plan)?;
    assert!(f
        .discover(p.clone())
        .unwrap_err()
        .to_string()
        .contains("DELIVERY"));
    f.0.coordinated = true;
    let bound = f.discover(p.clone())?;
    let mut next = p.clone();
    next.check_definitions[0].contract = "new rules".into();
    assert_ne!(bound.pin, f.discover(next.clone())?.pin);
    next.check_definitions[0]
        .catalogs
        .insert("users".into(), "new".into());
    assert!(f.discover(next).unwrap_err().to_string().contains("stale"));
    p.check_definitions[0].slots[0].formula = "changed".into();
    assert!(f
        .discover(p.clone())
        .unwrap_err()
        .to_string()
        .contains("stale"));
    p.check_definitions[0].slots[0].formula = "ID".into();
    p.jobs = f.bound()?.jobs;
    p.request.discovery = Some(bound);
    p.seal();
    // An attested preview is not permission to run after revocation.
    f.0.coordinated = false;
    assert!(f.execute(p).unwrap_err().to_string().contains("DELIVERY"));
    Ok(())
}

#[test]
fn reset_cannot_redirect_a_view_to_an_archive() -> Result<()> {
    let f = Fixture::new()?;
    f.execute(f.bound()?)?;
    let first = f.execute(derived(&f, Action::Initial, false)?)?;
    let db = f.current()?;
    db.execute("CREATE VIEW consumer AS SELECT ID FROM D", [])?;
    let reset = derived(&f, Action::Reset, false)?;
    assert!(f
        .execute(reset)
        .unwrap_err()
        .to_string()
        .contains("dependent view"));
    let sql: String = db.query_row(
        "SELECT sql FROM sqlite_schema WHERE name='consumer'",
        [],
        |r| r.get(0),
    )?;
    assert!(!sql.contains("_tq_archive"));
    assert_eq!(
        db.query_row("SELECT ID FROM consumer", [], |r| r.get::<_, i64>(0))?,
        1
    );
    let next = derived(&f, Action::Full, false)?;
    assert_eq!(
        next.request
            .discovery
            .unwrap()
            .previous
            .unwrap()
            .publication,
        first.publication
    );
    Ok(())
}

#[test]
fn missing_historical_slots_are_not_null_observations() -> Result<()> {
    let f = Fixture::new()?;
    f.execute(f.bound()?)?;
    let initial = f.execute(derived(&f, Action::Initial, false)?)?;
    let migrated = f.execute(derived(&f, Action::Incremental, true)?)?;
    let db = Connection::open_in_memory()?;
    db.execute("ATTACH ? AS dwh", [f.0.path.to_str().unwrap()])?;
    let i = pins::managed(&db, migrated, Some(initial.publication), now()?.as_secs())?;
    storage::prior_input(&db, &i)?;
    assert!(db
        .prepare("SELECT t.EXTRA FROM temp._tq_before_dwh_D t")
        .is_err());
    let v: Option<i64> =
        db.query_row("SELECT t.V FROM temp._tq_before_dwh_D t", [], |r| r.get(0))?;
    assert_eq!(v, None);
    Ok(())
}

#[test]
fn added_alias_recovers_the_actual_lower_bound() -> Result<()> {
    let f = Fixture::new()?;
    f.execute(f.bound()?)?;
    f.append(2, Some(15))?;
    f.execute(f.bound()?)?;
    let initial = f.execute(derived(&f, Action::Initial, false)?)?;
    f.append(3, Some(42))?;
    f.execute(f.bound()?)?;
    let mut p = derived(&f, Action::Incremental, true)?;
    p.definition.slots.last_mut().unwrap().formula = "V".into();
    p.request.discovery = None;
    p.request.discovery = Some(f.discover(p.clone())?);
    p.seal();
    let migrated = f.execute(p)?;
    let db = Connection::open_in_memory()?;
    db.execute("ATTACH ? AS dwh", [f.0.path.to_str().unwrap()])?;
    let i = pins::managed(&db, migrated, Some(initial.publication), now()?.as_secs())?;
    storage::prior_input(&db, &i)?;
    let v: i64 = db.query_row("SELECT t.EXTRA FROM temp._tq_before_dwh_D t", [], |r| {
        r.get(0)
    })?;
    assert_eq!(v, 15);
    Ok(())
}

#[test]
fn transition_example_prioritizes_the_key_and_both_offending_values() -> Result<()> {
    let f = Fixture::new()?;
    let mut p = f.bound()?;
    p.jobs[0].sql = "SELECT 'forbidden edge for STATUS' AS violation,1 AS batch,2 AS seq,
        1 AS was_present,1 AS is_present,100 AS old_AMOUNT,120 AS new_AMOUNT,
        7 AS old_BUYER_ID,7 AS new_BUYER_ID,17 AS old_ID,17 AS new_ID,
        'paid' AS old_STATUS,'pending' AS new_STATUS"
        .into();
    p.seal();
    let reason = f.execute(p).unwrap_err().to_string();
    for field in [
        "forbidden edge for STATUS",
        "batch=1",
        "seq=2",
        "old_STATUS=paid",
        "new_STATUS=pending",
        "old_ID=17",
        "new_ID=17",
    ] {
        assert!(reason.contains(field), "{reason}");
    }
    Ok(())
}

#[test]
fn descendants_attest_the_equations_at_the_consumed_version_not_the_head() -> Result<()> {
    let f = Fixture::new()?;
    f.execute(f.bound()?)?;
    let mut copy = derived(&f, Action::Initial, false)?;
    copy.read_equations.push(ReadEquation {
        address: address("dwh", "T"),
        used: true,
        formula: "V".into(),
        columns: vec!["V".into()],
        fingerprint: "old".into(),
    });
    copy.seal();
    let old = f.execute(copy)?;
    let mut child = derived(&f, Action::Initial, false)?;
    child.definition.address.table = "Child".into();
    child.definition.target = "shop.Child".into();
    child.request.target = child.definition.target.clone();
    child.reads = vec![address("dwh", "D")];
    child.jobs[0].sql = child.jobs[0].sql.replace("dwh.T", "dwh.D");
    child.request.discovery = None;
    child.request.discovery = Some(f.discover(child.clone())?);
    child.seal();
    let prior = f.execute(child)?;
    let mut changed = derived(&f, Action::Full, false)?;
    changed.read_equations = old.read_equations.clone();
    changed.read_equations[0].fingerprint = "other".into();
    changed.seal();
    f.execute(changed)?;
    let db = Connection::open_in_memory()?;
    db.execute("ATTACH ? AS dwh", [f.0.path.to_str().unwrap()])?;
    let cut = pins::managed(&db, prior.clone(), None, now()?.as_secs())?;
    assert_eq!(cut.publications.len(), 3);
    let at = cut
        .publications
        .iter()
        .find(|p| p.publication == old.publication)
        .unwrap();
    assert_eq!(at.read_equations, old.read_equations);
    db.execute(
        "DELETE FROM dwh._tq_publications WHERE target='shop.D' AND version=1",
        [],
    )?;
    let error = pins::managed(&db, prior, None, now()?.as_secs()).unwrap_err();
    assert!(error.to_string().contains("upstream unavailable"));
    Ok(())
}
