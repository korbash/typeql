use super::*;

mod probes;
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
            "INSERT INTO _TQ_DRAFTS VALUES(\'raw.EVENTS\',2,0,2,0,?)",
            [hash(&[])],
        )?;
        let error = f.discover(plan).unwrap_err();
        assert!(
            error.to_string().contains("content_hash mismatch"),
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
fn publication_accepts_history_and_replays_the_same_acknowledgement() -> Result<()> {
    use publish::{PublishReply, PublishRequest, RequestedPart};
    let (f, plan) = fixture()?;
    let db = f.source()?;
    db.execute_batch("DELETE FROM _TQ_DRAFTS")?;
    let mut request = PublishRequest {
        source: "raw.EVENTS".into(),
        generation: "initial".into(),
        batch_id: 1,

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
        f.0.publish_batch(req, "build", &plan, ("install", "first"), |state| {
            bind(plan.clone(), state).map_err(|e| e.to_string())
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
    request.parts.remove(0);
    let mut broken = f.0.clone();
    broken.progress = |point| {
        if point == Checkpoint::BeforeCommit {
            return Err("interrupted".into());
        }
        Ok(())
    };
    assert!(broken
        .publish_batch(&request, "build", &plan, ("install", "first"), |state| {
            bind(plan.clone(), state).map_err(|e| e.to_string())
        })
        .is_err());
    assert_eq!(count()?, 0);
    assert!(!storage::exists(&f.current()?, "main", "T")?);
    let reply = send(&request)?;
    assert!(
        matches!(&reply, PublishReply::Published { rows: 1, .. }),
        "{reply:?}"
    );
    assert_eq!(count()?, 1);
    assert_eq!(
        f.current()?
            .query_row("SELECT count(*) FROM T", [], |r| r.get::<_, u64>(0))?,
        1
    );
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
    db.execute("DELETE FROM BATCHES", [])?;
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
    db.execute_batch("CREATE TABLE NEXT(V INTEGER NOT NULL, _batch_id INTEGER NOT NULL,revision INTEGER NOT NULL,id INTEGER NOT NULL); INSERT INTO SCHEMAS SELECT source,9,version,'NEXT',layout,columns FROM SCHEMAS WHERE version=1;
        INSERT INTO NEXT VALUES(70,2,2,11)")?;
    let request = PublishRequest {
        source: "raw.EVENTS".into(),
        generation: "initial".into(),
        batch_id: 2,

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
        settings.publish_batch(&request, "build", &plan, ("install", "first"), |state| {
            let e = db
                .execute("UPDATE NEXT SET V=71 WHERE _batch_id=2", [])
                .unwrap_err();
            assert_eq!(
                e.sqlite_error_code(),
                Some(rusqlite::ErrorCode::DatabaseBusy)
            );
            bind(plan.clone(), state).map_err(|e| e.to_string())
        })
    };
    let approval = attempt(&f.0)?;
    let PublishReply::Rejected { ref violations, .. } = approval else {
        panic!("{approval:?}")
    };
    let token = violations[0].transition.as_ref().unwrap();
    assert_eq!(attempt(&f.0)?, approval);
    db.execute("UPDATE NEXT SET V=72 WHERE _batch_id=2", [])?;
    assert_ne!(attempt(&f.0)?, approval);
    db.execute("UPDATE NEXT SET V=70 WHERE _batch_id=2", [])?;
    let path = f.0.path.with_extension("json");
    std::fs::write(&path, serde_json::to_string(&[token])?)?;
    f.0.approvals = Some(path.clone());
    let published = attempt(&f.0)?;
    assert!(
        matches!(published, PublishReply::Published { .. }),
        "{published:?}"
    );
    std::fs::remove_file(path)?;
    Ok(())
}
