use super::*;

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
        f.0.publish_batch(req, "build", &plan, ("install", "first"), |cut| {
            let untouched: u64 = db
                .query_row("SELECT count(*) FROM BATCHES", [], |row| row.get(0))
                .unwrap();
            assert_eq!(untouched, 0);
            bind(plan.clone(), cut).map_err(|e| e.to_string())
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
        settings.publish_batch(&request, "build", &plan, ("install", "first"), |cut| {
            let e = db
                .execute("UPDATE LIVE SET V=71 WHERE _batch_id=2", [])
                .unwrap_err();
            assert_eq!(
                e.sqlite_error_code(),
                Some(rusqlite::ErrorCode::DatabaseBusy)
            );
            bind(plan.clone(), cut).map_err(|e| e.to_string())
        })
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
    f.current()?
        .execute_batch("DROP TABLE _tq_server_generation")?;
    let delivery = bound(&f, plan)?;
    assert_eq!(delivery.schema_changes[0].id, *token);
    assert_eq!(
        delivery.schema_changes[0].decision,
        SchemaDecision::Confirmed
    );
    f.execute(delivery)?;
    std::fs::remove_file(path)?;
    Ok(())
}
