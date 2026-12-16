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
