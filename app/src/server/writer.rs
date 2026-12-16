//! Server generation identity and fencing for the SQLite adapter. The
//! durable intent is visible before a child can execute. A delayed child
//! must present that exact intent *under* the generation's writer lock.
use super::{generation, pinned_generation, Config, Result};
use rusqlite::{params, Connection, OpenFlags, Transaction};
use std::path::Path;
use typeql_protocol::refresh::RefreshPlan;

pub(super) fn db(e: rusqlite::Error) -> String {
    format!("server journal: {e}")
}

fn installation(tx: &Transaction<'_>) -> Result<String> {
    tx.query_row(
        "SELECT installation FROM tq_server_state WHERE singleton=1",
        [],
        |r| r.get(0),
    )
    .map_err(db)
}

pub fn register_generation(tx: &Transaction<'_>, target: &Connection, release: &str) -> Result<()> {
    target
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS _tq_server_generation(
             singleton INTEGER PRIMARY KEY CHECK(singleton=1),
             installation TEXT NOT NULL, release TEXT NOT NULL)",
        )
        .map_err(db)?;
    let installation = installation(tx)?;
    target
        .execute(
            "INSERT INTO _tq_server_generation VALUES (1,?,?) ON CONFLICT(singleton) DO NOTHING",
            params![installation, release],
        )
        .map_err(db)?;
    verify(target, &installation, release)
}

pub(super) fn verify(target: &Connection, installation: &str, release: &str) -> Result<()> {
    target
        .query_row(
            "SELECT 1 FROM _tq_server_generation
            WHERE singleton=1 AND installation=? AND release=?",
            params![installation, release],
            |_| Ok(()),
        )
        .map_err(|_| "server: SQLite generation identity mismatch".into())
}

/// A persisted pointer does not prove that the same file is still mounted.
/// Resolve its sibling under this exact journal, without creating anything.
pub(crate) fn check_generation(tx: &Transaction<'_>, release: &str) -> Result<()> {
    let path = tx
        .path()
        .ok_or("server: expected a SQLite installation path")?;
    let path = super::config::generation_path(Path::new(path), release)?;
    let target = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| "server: SQLite generation unavailable")?;
    verify(&target, &installation(tx)?, release)
}

pub(super) fn open(config: &Config, tx: &Transaction<'_>) -> Result<Connection> {
    let release = pinned_generation(tx)?;
    let path = generation(config, &release)?;
    let target = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|_| "server: SQLite generation unavailable")?;
    verify(&target, &installation(tx)?, &release)?;
    Ok(target)
}

pub(super) fn reserve(config: &Config, tx: &Transaction<'_>) -> Result<()> {
    open(config, tx)?;
    tx.execute(
        "INSERT OR IGNORE INTO tq_server_reserved(release) VALUES (?)",
        [pinned_generation(tx)?],
    )
    .map_err(db)?;
    Ok(())
}

/// Called after BEGIN IMMEDIATE and before any data DML. The journal
/// cannot revoke a ticket until it has acquired this same generation
/// lock. Standalone destinations have no marker and require no server.
pub fn check_writer(
    tx: &Transaction<'_>,
    plan: &RefreshPlan,
    journal: Option<&Path>,
    ticket: Option<&str>,
) -> Result<()> {
    let schema = format!(
        "\"{}\"",
        plan.definition.address.database.replace('"', "\"\"")
    );
    let managed: bool = tx
        .query_row(
            &format!(
                "SELECT EXISTS(SELECT 1 FROM {schema}.sqlite_schema
            WHERE name='_tq_server_generation' COLLATE NOCASE)"
            ),
            [],
            |r| r.get(0),
        )
        .map_err(db)?;
    if !managed && journal.is_none() {
        return Ok(());
    }
    let file = journal.ok_or("refresh: server-controlled SQLite generation")?;
    let (owner, release): (String, String) = tx
        .query_row(
            &format!(
                "SELECT installation,release FROM {schema}._tq_server_generation WHERE singleton=1"
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(db)?;
    let expected = file.with_file_name(format!("tq_release_{release}.sqlite"));
    let path: String = tx
        .query_row(
            "SELECT file FROM pragma_database_list WHERE name=?",
            [&plan.definition.address.database],
            |r| r.get(0),
        )
        .map_err(db)?;
    if std::fs::canonicalize(&expected).ok().as_deref() != Some(Path::new(&path)) {
        return Err("refresh: unexpected SQLite generation path".into());
    }
    let mut connection =
        Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(db)?;
    // Candidate writes must observe an in-progress switch before deciding
    // they are still closed. A reserved writer is already serialized.
    let control = connection
        .transaction_with_behavior(if ticket.is_some() {
            rusqlite::TransactionBehavior::Deferred
        } else {
            rusqlite::TransactionBehavior::Immediate
        })
        .map_err(db)?;
    if owner != installation(&control)? {
        return Err("refresh: different server installation".into());
    }
    let permitted = match ticket {
        // Direct execution before opening a *closed* candidate only.
        None => control
            .query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM tq_server_reserved WHERE release=?)",
                [release],
                |r| r.get::<_, bool>(0),
            )
            .map_err(db)?,
        Some(ticket) => control
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM tq_server_operations o
                JOIN tq_server_generation g USING(release)
                WHERE o.release=? AND o.plan_id=? AND o.ticket=?
                  AND o.receipt IS NULL AND NOT o.cancelled)",
                params![release, plan.plan_id, ticket],
                |r| r.get(0),
            )
            .map_err(db)?,
    };
    if !permitted {
        return Err("stale: invalid or revoked server writer".into());
    }
    Ok(())
}
