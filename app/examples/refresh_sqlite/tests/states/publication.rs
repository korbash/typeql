use super::*;

mod probes;
use typeql_core::refresh::{HistoryDelivery, HistoryProbe};

fn program(jobs: Vec<Job>) -> HistoryDelivery {
    HistoryDelivery {
        jobs,
        lookups: BTreeSet::new(),
        probes: BTreeSet::new(),
    }
}

fn input(history: bool) -> Result<(Fixture, RefreshPlan)> {
    if history {
        fixture()
    } else {
        let f = Fixture::new()?;
        let plan = f.plan();
        Ok((f, plan))
    }
}

#[test]
fn an_initial_snapshot_is_invisible_until_the_whole_manifest_commits() -> Result<()> {
    for history in [false, true] {
        let (f, plan) = input(history)?;
        let db = f.source()?;
        // Keep the intended manifest in the supplier's private staging
        // area. The public registry is initially empty.
        db.execute_batch(
            "ALTER TABLE BATCHES RENAME TO intended;
                          CREATE TABLE BATCHES AS SELECT * FROM intended WHERE 0",
        )?;
        let absent = || {
            let err = f.discover(plan.clone()).unwrap_err();
            assert!(
                err.to_string().contains("no published initial snapshot"),
                "{err}"
            );
            assert!(!f.0.path.exists());
        };
        if history {
            db.execute_batch("UPDATE LIVE SET revision='unfinished'")?;
            absent();
            db.execute_batch("UPDATE LIVE SET revision=1")?;
        } else {
            db.execute_batch("UPDATE EVENTS SET _op='unfinished'")?;
            absent();
            db.execute_batch("UPDATE EVENTS SET _op='update'")?;
        }
        absent();
        db.execute_batch("BEGIN IMMEDIATE")?;
        if history {
            db.execute_batch("INSERT INTO BATCHES SELECT * FROM intended WHERE version=1")?;
            absent();
            db.execute_batch("INSERT INTO BATCHES SELECT * FROM intended WHERE version=0")?;
        } else {
            db.execute_batch("INSERT INTO BATCHES SELECT * FROM intended")?;
        }
        absent();
        db.execute_batch("COMMIT")?;
        let receipt = f.execute(if history {
            bound(&f, plan)?
        } else {
            f.bound()?
        })?;
        assert_eq!(receipt.positions[0].version, 1);
        assert_eq!(receipt.counters.inserted, 1);
    }
    Ok(())
}

// Model two attempts at completing the same supplier job. The source
// database, not the consumer ledger, is authoritative after losing a reply.
#[test]
fn two_publishers_reconcile_a_lost_reply_without_a_second_delivery() -> Result<()> {
    for history in [false, true] {
        let (f, plan) = input(history)?;
        let prepare = || {
            if history {
                bound(&f, plan.clone())
            } else {
                f.bound()
            }
        };
        f.execute(prepare()?)?;
        let source = f.source()?;
        let (table, ready, complete) = if history {
            source.execute_batch("INSERT INTO LIVE VALUES(77,2,2,10)")?;
            (
                "LIVE",
                "id=10 AND revision=2 AND V=77",
                format!(
                    "SELECT 'raw.EVENTS',2,0,8,'delta',0,2,'[0,1]',0,'{}'
                 UNION ALL SELECT 'raw.EVENTS',2,1,4,'delta',0,2,'[0,1]',1,'{}'",
                    hash(&[]),
                    hash(&[&[77, 2, 10, 2]])
                ),
            )
        } else {
            source.execute_batch("INSERT INTO EVENTS VALUES(2,1,'update',1,77)")?;
            (
                "EVENTS",
                "ID=1 AND _op='update' AND _seq=1 AND V=77",
                "SELECT 'raw.EVENTS',2,'delta',0,1,2".to_owned(),
            )
        };
        let path = f.0.raw.as_ref().unwrap();
        let attempt = || {
            let mut writer = Connection::open(path).unwrap();
            let tx = writer
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            let count = |sql: &str| tx.query_row(sql, [], |r| r.get::<_, usize>(0)).unwrap();
            // Validate the frozen draft on every retry, including when
            // another publisher completed before this write lock.
            assert_eq!(
                count(&format!("SELECT count(*) FROM {table} WHERE _batch_id=2")),
                1
            );
            assert_eq!(
                count(&format!(
                    "SELECT count(*) FROM {table} WHERE _batch_id=2 AND {ready}"
                )),
                1
            );
            if history {
                assert_eq!(count("SELECT count(*) FROM GONE WHERE _batch_id=2"), 0);
            }
            let current = "SELECT * FROM BATCHES WHERE source='raw.EVENTS' AND batch_id=2";
            let existing = count(&format!("SELECT count(*) FROM ({current})"));
            if existing > 0 {
                assert_eq!(existing, if history { 2 } else { 1 });
                assert_eq!(
                    count(&format!(
                        "SELECT count(*) FROM ({current} EXCEPT SELECT * FROM ({complete}))"
                    )),
                    0
                );
                assert_eq!(
                    count(&format!(
                        "SELECT count(*) FROM ({complete} EXCEPT {current})"
                    )),
                    0
                );
                tx.commit().unwrap();
                return Ok(());
            }
            assert_eq!(
                count("SELECT max(batch_id) FROM BATCHES WHERE source='raw.EVENTS'"),
                1
            );
            tx.execute(&format!("INSERT INTO BATCHES {complete}"), [])
                .unwrap();
            tx.commit().unwrap();
            Err(std::io::ErrorKind::ConnectionAborted)
        };
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|s| {
            let publish = || {
                start.wait();
                attempt()
            };
            let a = s.spawn(publish);
            let b = s.spawn(publish);
            let outcomes = [a.join().unwrap(), b.join().unwrap()];
            assert!(outcomes.contains(&Err(std::io::ErrorKind::ConnectionAborted)));
            assert!(outcomes.contains(&Ok(())));
        });
        assert_eq!(attempt(), Ok(()));
        let receipt = f.execute(prepare()?)?;
        assert_eq!(receipt.positions[0].version, 2);
        assert_eq!(receipt.counters.operations, 1);
        assert_eq!(receipt.counters.written, 1);
        assert_eq!(
            f.current()?
                .query_row("SELECT count(*) FROM T WHERE V=77", [], |row| row
                    .get::<_, u64>(0))?,
            1
        );
    }
    Ok(())
}

// Compare the entire discovery (including signatures) at a fixed clock,
// then recheck the original plan after several separate draft commits.
#[test]
fn unpublished_rows_cannot_invalidate_or_change_either_cut() -> Result<()> {
    for history in [false, true] {
        let (f, plan) = input(history)?;
        let raw = f.source()?;
        let db = connection()?;
        db.execute("ATTACH ? AS raw", [read_only(f.0.raw.as_ref().unwrap())?])?;
        db.execute_batch("ATTACH ':memory:' AS dwh")?;
        let cut = || -> Result<Discovery> { Ok(pins::discover(&db, &plan, &f.0, 1800000000)?.0) };
        let initial = cut()?;
        let prepared = if history {
            bound(&f, plan.clone())?
        } else {
            f.bound()?
        };
        let drafts = if history {
            [
                "INSERT INTO LIVE VALUES(9,3,3,10)",
                "INSERT INTO LIVE VALUES(x'00',2,'unfinished',10)",
                "UPDATE LIVE SET V=8,revision=2 WHERE _batch_id=2",
                "DELETE FROM LIVE WHERE _batch_id=2",
            ]
        } else {
            [
                "INSERT INTO EVENTS VALUES(3,1,'update',1,9)",
                "INSERT INTO EVENTS VALUES(2,'bad','draft',NULL,-1)",
                "UPDATE EVENTS SET _seq=1,_op='update',ID=1,V=8 WHERE _batch_id=2",
                "DELETE FROM EVENTS WHERE _batch_id=2",
            ]
        };
        for edit in drafts {
            raw.execute_batch(edit)?;
            assert_eq!(cut()?, initial, "{edit}");
        }
        let receipt = f.execute(prepared)?;
        assert_eq!(receipt.positions[0].version, 1);
        assert_eq!(receipt.counters.rows_after, 1);
    }
    Ok(())
}

#[test]
fn published_number_in_an_undeclared_branch_or_old_table_blocks_the_cut() -> Result<()> {
    for old_table in [false, true] {
        let (f, plan) = fixture()?;
        f.execute(bound(&f, plan.clone())?)?;
        let raw = f.source()?;
        raw.execute_batch("INSERT INTO LIVE VALUES(6,2,2,10)")?;
        if old_table {
            raw.execute_batch(
                "CREATE TABLE NEXT(V INTEGER NOT NULL, _batch_id INTEGER NOT NULL,
                                   revision INTEGER NOT NULL, id INTEGER NOT NULL);
                 INSERT INTO SCHEMAS SELECT source,5,version,'NEXT',layout,columns
                   FROM SCHEMAS WHERE schema_version=4",
            )?;
        }
        assert!(f.discover(plan.clone())?.intervals[0].batches.is_empty());
        raw.execute(
            "INSERT INTO BATCHES VALUES('raw.EVENTS',2,?,?,'delta',0,2,?,0,?)",
            params![
                i64::from(old_table),
                if old_table { 5 } else { 8 },
                if old_table { "[1]" } else { "[0]" },
                hash(&[])
            ],
        )?;
        let error = f.discover(plan).unwrap_err();
        assert!(
            error.to_string().contains("undeclared state part"),
            "{error}"
        );
        let n: u64 = f
            .current()?
            .query_row("SELECT COUNT(*) FROM T__typeql_batches", [], |r| r.get(0))?;
        assert_eq!(n, 1);
    }
    Ok(())
}

#[test]
fn server_publishes_without_writing_history_and_replays_after_acceptance() -> Result<()> {
    use publish::{PublishReply, PublishRequest, RequestedPart};
    let (f, plan) = fixture()?;
    let db = f.source()?;
    db.execute_batch("DELETE FROM BATCHES")?;
    let mut request = PublishRequest {
        source: "raw.EVENTS".into(),
        generation: "initial".into(),
        batch_id: 1,
        kind: BatchKind::Snapshot,
        breaking: false,
        parts: vec![
            RequestedPart {
                version: 0,
                schema_version: 8,
                expected_rows: 0,
            },
            RequestedPart {
                version: 1,
                schema_version: 4,
                expected_rows: 1,
            },
        ],
    };
    f.current()?.execute_batch(
        "CREATE TABLE _tq_server_generation(singleton,installation,release);
        INSERT INTO _tq_server_generation VALUES(1,'install','first')",
    )?;
    let send = |req: &PublishRequest| {
        f.0.publish_batch(req, "build", &plan, ("install", "first"), |_, registry| {
            let untouched: u64 = db
                .query_row("SELECT count(*) FROM BATCHES", [], |row| row.get(0))
                .unwrap();
            assert_eq!(untouched, 0);
            assert_eq!(registry.batches.len(), 1);
            Ok(program(delivery_jobs(&plan, registry.batches[0].batch_id)))
        })
    };
    let count = || {
        db.query_row("SELECT count(*) FROM BATCHES", [], |row| {
            row.get::<_, u64>(0)
        })
    };
    f.current()?
        .execute("UPDATE _tq_server_generation SET installation='other'", [])?;
    assert!(send(&request).is_err());
    let saved = f.0.path.with_extension("other");
    std::fs::rename(&f.0.path, &saved)?;
    assert!(send(&request).is_err());
    assert!(!f.0.path.exists());
    std::fs::rename(saved, &f.0.path)?;
    f.current()?.execute(
        "UPDATE _tq_server_generation SET installation='install'",
        [],
    )?;
    assert_eq!(count()?, 0);
    request.parts[1].expected_rows = 0;
    assert!(matches!(send(&request)?, PublishReply::Rejected { .. }));
    request.parts[1].expected_rows = 1;
    let deleted = request.parts.remove(0);
    assert!(matches!(send(&request)?, PublishReply::Rejected { .. }));
    assert_eq!(count()?, 0);
    request.parts.insert(0, deleted);
    let reply = send(&request)?;
    assert!(
        matches!(&reply, PublishReply::Published { rows: 1, .. }),
        "{reply:?}"
    );
    assert_eq!(count()?, 2);
    assert!(!storage::exists(&f.current()?, "main", "T")?);
    assert_eq!(f.0.replay_batch(&request)?, Some(reply.clone()));
    assert_eq!(send(&request)?, reply);
    assert!(db.execute("UPDATE LIVE SET V=50", []).is_err());
    assert!(db
        .execute("INSERT INTO GONE SELECT _batch_id,1,1 FROM LIVE", [])
        .is_err());
    assert!(db.execute("DELETE FROM BATCHES", []).is_err());
    assert!(db.execute("DELETE FROM SCHEMAS", []).is_err());
    db.execute("INSERT INTO LIVE SELECT V,7,1,10 FROM LIVE", [])?;
    f.current()?
        .execute_batch("DROP TABLE _tq_server_generation")?;
    f.execute(bound(&f, plan.clone())?)?;
    assert_eq!(f.0.replay_batch(&request)?, Some(reply));
    request.breaking = true;
    assert_eq!(f.0.replay_batch(&request)?, Some(PublishReply::Conflict));
    request.breaking = false;
    db.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER,
        false,
    )?;
    db.execute("UPDATE LIVE SET V=9 WHERE _batch_id=1", [])?;
    assert_eq!(f.0.replay_batch(&request)?, Some(PublishReply::Conflict));
    db.execute("UPDATE LIVE SET V=42 WHERE _batch_id=1", [])?;
    db.execute("DELETE FROM BATCHES WHERE version=0", [])?;
    assert_eq!(f.0.replay_batch(&request)?, Some(PublishReply::Conflict));
    Ok(())
}

#[test]
fn server_pins_the_approval_time_and_locks_the_draft() -> Result<()> {
    use publish::{PublishReply, PublishRequest, RequestedPart};
    let (mut f, mut plan) = fixture()?;
    plan.definition.on_schema_change = SchemaPolicy::Stop;
    plan.seal();
    f.execute(bound(&f, plan.clone())?)?;
    let db = f.source()?;
    db.busy_timeout(Duration::ZERO)?;
    db.execute_batch("INSERT INTO SCHEMAS SELECT source,9,version,input_table,layout,columns FROM SCHEMAS WHERE version=1;
        INSERT INTO LIVE VALUES(70,2,2,11)")?;
    let request = PublishRequest {
        source: "raw.EVENTS".into(),
        generation: "initial".into(),
        batch_id: 2,
        kind: BatchKind::Delta,
        breaking: false,
        parts: vec![RequestedPart {
            version: 1,
            schema_version: 9,
            expected_rows: 1,
        }],
    };
    f.current()?.execute_batch(
        "CREATE TABLE _tq_server_generation(singleton,installation,release);
        INSERT INTO _tq_server_generation VALUES(1,'install','first')",
    )?;
    let attempt = |settings: &Settings| {
        settings.publish_batch(
            &request,
            "build",
            &plan,
            ("install", "first"),
            |_, registry| {
                let e = db
                    .execute("UPDATE LIVE SET V=71 WHERE _batch_id=2", [])
                    .unwrap_err();
                assert_eq!(
                    e.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseBusy)
                );
                assert_eq!(registry.batches.len(), 1);
                Ok(program(delivery_jobs(&plan, registry.batches[0].batch_id)))
            },
        )
    };
    let approval = attempt(&f.0)?;
    let PublishReply::Rejected { ref violations, .. } = approval else {
        panic!("{approval:?}")
    };
    let token = violations[0].transition.as_ref().unwrap();
    assert_eq!(attempt(&f.0)?, approval);
    db.execute("UPDATE LIVE SET V=72 WHERE _batch_id=2", [])?;
    assert_ne!(attempt(&f.0)?, approval);
    db.execute("UPDATE LIVE SET V=70 WHERE _batch_id=2", [])?;
    let path = f.0.path.with_extension("json");
    std::fs::write(&path, serde_json::to_string(&[token])?)?;
    f.0.approvals = Some(path.clone());
    let published = attempt(&f.0)?;
    assert!(
        matches!(published, PublishReply::Published { .. }),
        "{published:?}"
    );
    // Approve a second transition while the first one is still waiting
    // for a separate, one-number refresh. The approval must not depend
    // on whether that first consumption already happened.
    f.0.max_batches = 1;
    db.execute_batch("INSERT INTO SCHEMAS SELECT source,12,version,input_table,layout,columns FROM SCHEMAS WHERE schema_version=9;
        INSERT INTO LIVE VALUES(81,3,8,11)")?;
    let mut next = request.clone();
    next.batch_id = 3;
    next.parts[0].schema_version = 12;
    let third = || {
        f.0.publish_batch(
            &next,
            "build",
            &plan,
            ("install", "first"),
            |_, registry| Ok(program(delivery_jobs(&plan, registry.batches[0].batch_id))),
        )
    };
    let PublishReply::Rejected { violations, .. } = third()? else {
        panic!("missing approval")
    };
    let later = violations[0].transition.as_ref().unwrap();
    std::fs::write(&path, serde_json::to_string(&[token, later])?)?;
    assert!(matches!(third()?, PublishReply::Published { .. }));
    f.current()?
        .execute_batch("DROP TABLE _tq_server_generation")?;
    let delivery = bound(&f, plan.clone())?;
    assert_eq!(delivery.schema_changes[0].id, *token);
    assert_eq!(
        delivery.schema_changes[0].decision,
        SchemaDecision::Confirmed
    );
    f.execute(delivery)?;
    let delivery = bound(&f, plan)?;
    assert_eq!(delivery.schema_changes[0].id, *later);
    assert_eq!(
        delivery.schema_changes[0].decision,
        SchemaDecision::Confirmed
    );
    f.execute(delivery)?;
    std::fs::remove_file(path)?;
    Ok(())
}

#[test]
fn publication_can_outrun_a_one_batch_refresh() -> Result<()> {
    use publish::{PublishReply, PublishRequest, RequestedPart};
    let (mut f, plan) = fixture()?;
    f.0.max_batches = 1;
    let initial = f.execute(bound(&f, plan.clone())?)?;
    assert_eq!(initial.positions[0].version, 1);
    let managed = f.current()?;
    managed.execute_batch(
        "CREATE TABLE _tq_server_generation(singleton,installation,release);
        INSERT INTO _tq_server_generation VALUES(1,'install','first')",
    )?;
    let db = f.source()?;
    db.execute_batch("INSERT INTO LIVE VALUES(80,2,7,10),(70,3,5,10),(80,4,7,10)")?;
    for id in 2..=4 {
        let request = PublishRequest {
            source: "raw.EVENTS".into(),
            generation: "initial".into(),
            batch_id: id,
            kind: BatchKind::Delta,
            breaking: false,
            parts: vec![RequestedPart {
                version: 1,
                schema_version: 4,
                expected_rows: 1,
            }],
        };
        let reply=f.0.publish_batch(&request,"build",&plan,("install","first"),|_,registry|{
            assert_eq!(registry.batches.len(),1);
            assert_eq!(registry.batches[0].batch_id,id);
            let mut jobs=delivery_jobs(&plan,id);
            if id==4 {
                // Both the earlier direct delivery and the unmaterialized
                // late revision exist but neither belongs in Stage::Old.
                jobs.push(Job{id:"exact_pair".into(),role:JobRole::Check,sql:
                    "SELECT 1 WHERE (SELECT count(*) FROM temp._tq_old)<>1 OR
                     NOT EXISTS(SELECT 1 FROM temp._tq_old WHERE id=10 AND revision=7 AND V=80 AND FIRST_ID=2)
                     OR (SELECT COUNT(*) FROM temp._tq_before_dwh_T WHERE V=80)<>1".into()});
            }
            let mut delivery = program(jobs);
            delivery.lookups.insert((plan.definition.address.clone(),vec!["V".into()]));
            delivery.probes.insert(HistoryProbe {
                address:plan.definition.address.clone(), columns:vec!["V".into()], local_fields:vec!["V".into()], changed:false, null_safe:false,version:None,
            });
            Ok(delivery)
        })?;
        assert!(matches!(reply, PublishReply::Published { .. }), "{reply:?}");
        assert_eq!(f.0.replay_batch(&request)?, Some(reply));
        assert_eq!(
            managed.query_row("SELECT count(*) FROM T", [], |row| row.get::<_, usize>(0))?,
            1
        );
    }
    assert_eq!(
        db.query_row("SELECT min(batch_id) FROM _tq_published", [], |row| row
            .get::<_, usize>(
            0
        ))?,
        2
    );
    assert!(db.execute("DELETE FROM _tq_pairs", []).is_err());
    assert!(db.execute("UPDATE _tq_latest SET revision=1", []).is_err());
    assert!(db.execute("DELETE FROM _tq_frontier", []).is_err());
    assert_eq!(
        db.query_row("SELECT revision FROM _tq_latest WHERE id=10", [], |row| row
            .get::<_, usize>(0))?,
        7
    );
    assert!(db.execute("DELETE FROM _tq_lookups", []).is_err());
    // Supplier writes never create indexes on managed data. Only the
    // target executor can resolve a protected selector into a real slot.
    {
        let mut owner = connection()?;
        owner.execute("ATTACH ? AS raw", [read_only(f.0.raw.as_ref().unwrap())?])?;
        owner.execute("ATTACH ? AS dwh", [f.0.path.to_str().unwrap()])?;
        let tx = owner.transaction()?;
        assert_eq!(
            tx.query_row(
                "SELECT COUNT(*) FROM dwh.sqlite_schema WHERE name GLOB '_tq_reference_*'",
                [],
                |row| row.get::<_, usize>(0)
            )?,
            0
        );
        super::super::super::publication::lookups::prepare(&tx, &f.0, &plan.definition)?;
        tx.execute_batch(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<500)
            INSERT INTO dwh.T(id,V,revision,FIRST_ID,GEN,VER,updated_at) SELECT 100+i,i,1,1,'g',1,1 FROM n",
        )?;
        let search: String = tx.query_row(
            "EXPLAIN QUERY PLAN SELECT id FROM dwh.T WHERE V=?",
            [19],
            |row| row.get(3),
        )?;
        assert!(
            search.contains("SEARCH") && search.contains("_tq_reference_"),
            "{search}"
        );
        tx.rollback()?;
    }
    managed.execute_batch("DROP TABLE _tq_server_generation")?;
    for id in 2..=4 {
        let prepared = bound(&f, plan.clone())?;
        let cut = prepared.request.discovery.as_ref().unwrap();
        assert_eq!(cut.intervals[0].batches.len(), 1);
        assert_eq!(cut.intervals[0].to.version, id);
        assert_eq!(cut.available_through, (id < 4).then_some(4));
        assert_eq!(f.execute(prepared)?.positions[0].version, id);
    }
    assert_eq!(
        managed.query_row(
            "SELECT FIRST_ID FROM T WHERE id=10 AND revision=7",
            [],
            |row| row.get::<_, usize>(0)
        )?,
        2
    );
    Ok(())
}
#[test]
fn pending_reference_checks_only_intersecting_ids_including_intermediate_deleted() -> Result<()> {
    related(false)
}

#[test]
fn pending_handover_is_temporarily_unavailable_even_with_a_disjoint_id() -> Result<()> {
    related(true)
}

fn related(direct: bool) -> Result<()> {
    use publish::{PublishReply, PublishRequest, RequestedPart};
    let (mut f, plan) = fixture()?;
    f.0.coordinated = true;
    f.execute(bound(&f, plan.clone())?)?;
    f.current()?.execute_batch(
        "CREATE TABLE _tq_server_generation(singleton,installation,release);
        INSERT INTO _tq_server_generation VALUES(1,'install','first')",
    )?;
    let db = f.source()?;
    db.execute_batch("INSERT INTO GONE VALUES(2,2,10); INSERT INTO LIVE VALUES(50,3,3,10);
        CREATE TABLE DROPPED(_batch_id INTEGER NOT NULL, revision INTEGER NOT NULL, id INTEGER NOT NULL);
        CREATE TABLE OTHER_LIVE(V INTEGER NOT NULL,_batch_id INTEGER NOT NULL, revision INTEGER NOT NULL, id INTEGER NOT NULL);
        INSERT INTO SCHEMAS SELECT 'raw.OTHER',schema_version,version,
            CASE version WHEN 0 THEN 'DROPPED' ELSE 'OTHER_LIVE' END,layout,columns FROM SCHEMAS;
        INSERT INTO OTHER_LIVE VALUES(10,1,1,99)")?;
    let part = |version, expected_rows| RequestedPart {
        version,
        schema_version: if version == 0 { 8 } else { 4 },
        expected_rows,
    };
    if direct {
        db.execute(
            "INSERT INTO BATCHES VALUES('raw.EVENTS',2,0,8,'delta',0,2,'[0]',1,?)",
            [hash(&[&[2, 10, 2]])],
        )?;
    } else {
        for (batch_id, version) in [(2, 0), (3, 1)] {
            let request = PublishRequest {
                source: "raw.EVENTS".into(),
                generation: "g2".into(),
                batch_id,
                kind: BatchKind::Delta,
                breaking: false,
                parts: vec![part(version, 1)],
            };
            let reply =
                f.0.publish_batch(&request, "build", &plan, ("install", "first"), |_, _| {
                    Ok(program(delivery_jobs(&plan, batch_id)))
                })?;
            assert!(matches!(reply, PublishReply::Published { .. }), "{reply:?}");
        }
    }
    let mut second = plan.clone();
    second.request.target = "shop.OTHER".into();
    second.definition.target = second.request.target.clone();
    second.definition.address = address("dwh", "OTHER");
    second.definition.input = Some(address("raw", "OTHER"));
    second.reads = vec![address("raw", "OTHER"), plan.definition.address.clone()];
    second.check_reads = vec![(
        plan.definition.address.clone(),
        plan.definition.slots.clone(),
    )];
    second.check_definitions = vec![plan.definition.clone()];
    second.seal();
    let request = PublishRequest {
        source: "raw.OTHER".into(),
        generation: "initial".into(),
        batch_id: 1,
        kind: BatchKind::Snapshot,
        breaking: false,
        parts: vec![part(0, 0), part(1, 1)],
    };
    let send =
        || {
            f.0.publish_batch(&request, "build", &second, ("install", "first"), |_, _| {
                let mut jobs = delivery_jobs(&second, 1);
                jobs.push(Job{id:"batch_1_pending_reference_dwh_T_0".into(),role:JobRole::Check,
            sql:"SELECT 1 FROM temp._tq_delivery_1 d JOIN temp._tq_before_dwh_T t ON t.id=d.V
                 WHERE t.VER IS NULL".into()});
                let mut delivery = program(jobs);
                delivery
                    .lookups
                    .insert((plan.definition.address.clone(), vec!["id".into()]));
                delivery.probes.insert(HistoryProbe {
                    address: plan.definition.address.clone(),
                    columns: vec!["id".into()],
                    local_fields: vec!["V".into()],
                    changed: false,
                    null_safe: false,
                    version: None,
                });
                Ok(delivery)
            })
        };
    assert_eq!(send()?, PublishReply::Unavailable);
    db.execute("UPDATE OTHER_LIVE SET V=11", [])?;
    if direct {
        assert_eq!(send()?, PublishReply::Unavailable);
    } else {
        assert!(matches!(send()?, PublishReply::Published { .. }));
    }
    Ok(())
}
