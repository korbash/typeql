use super::*;

mod probes;
#[test]
fn publication_accepts_history_and_replays_the_same_acknowledgement() -> Result<()> {
    use publish::{PublishReply, PublishRequest};
    let (f, plan) = fixture()?;
    let db = f.source()?;
    db.execute_batch("DELETE FROM _TQ_DRAFTS")?;
    let mut request = PublishRequest {
        source: "raw.EVENTS".into(),
        generation: "initial".into(),
        batch_id: 1,
        breaking: false,
        rows: 1,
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
    request.rows = 0;
    assert!(matches!(send(&request)?, PublishReply::Rejected { .. }));
    request.rows = 1;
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
    assert!(db.execute("UPDATE EVENTS SET params='{}'", []).is_err());
    let copy = |batch: u64| {
        db.execute(
            "INSERT INTO EVENTS SELECT ?,id,revision+1,version,params FROM EVENTS WHERE _batch_id=1",
            [batch],
        )
    };
    assert!(copy(1).is_err());
    assert!(db.execute("DELETE FROM BATCHES", []).is_err());
    copy(7)?;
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
    db.execute("UPDATE EVENTS SET _batch_id=9 WHERE _batch_id=1", [])?;
    assert_eq!(f.0.replay_batch(&request)?, Some(PublishReply::Conflict));
    db.execute("UPDATE EVENTS SET _batch_id=1 WHERE _batch_id=9", [])?;
    db.execute("DELETE FROM BATCHES", [])?;
    assert_eq!(f.0.replay_batch(&request)?, Some(PublishReply::Conflict));
    Ok(())
}

#[test]
fn the_server_locks_the_delivery_while_it_is_checked() -> Result<()> {
    use publish::{PublishReply, PublishRequest};
    let (f, plan) = fixture()?;
    f.execute(bound(&f, plan.clone())?)?;
    let db = f.source()?;
    db.busy_timeout(Duration::ZERO)?;
    db.execute_batch("INSERT INTO EVENTS VALUES(2,11,2,1,'{\"v\":70}')")?;
    let request = PublishRequest {
        source: "raw.EVENTS".into(),
        generation: "initial".into(),
        batch_id: 2,
        breaking: false,
        rows: 1,
    };
    f.current()?.execute_batch(
        "CREATE TABLE _tq_server_generation(singleton,installation,release);
        INSERT INTO _tq_server_generation VALUES(1,'install','first')",
    )?;
    let published =
        f.0.publish_batch(&request, "build", &plan, ("install", "first"), |state| {
            let e = db
                .execute("UPDATE EVENTS SET params='{}' WHERE _batch_id=2", [])
                .unwrap_err();
            assert_eq!(
                e.sqlite_error_code(),
                Some(rusqlite::ErrorCode::DatabaseBusy)
            );
            bind(plan.clone(), state).map_err(|e| e.to_string())
        })?;
    assert!(
        matches!(published, PublishReply::Published { .. }),
        "{published:?}"
    );
    Ok(())
}
