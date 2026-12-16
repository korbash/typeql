//! A separate SQLite file keeps POST and GET available throughout the
//! publisher's BEGIN IMMEDIATE on the release journal. The pair is created in
//! one rollback-journal transaction. Once bound, neither file is recreated.
use super::{hex, lock, Row, Store};
use crate::server::{Config, Journal, Result};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use rusqlite::{
    params, params_from_iter, Connection, OpenFlags, OptionalExtension, Transaction,
    TransactionBehavior,
};
use sha2::{Digest, Sha256};
use std::fs::{File, TryLockError};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

fn db(e: rusqlite::Error) -> String {
    format!("batch queue: {e}")
}

fn path(config: &Config) -> PathBuf {
    config.journal.with_extension("queue.sqlite")
}

type Identity = (String, String);

fn identity(tx: &Transaction<'_>) -> Result<Option<Identity>> {
    if !tx.table_exists(None, "tq_server_queue").map_err(db)? {
        return Ok(None);
    }
    tx.query_row(
        "SELECT installation, queue_id FROM tq_server_state JOIN tq_server_queue USING(singleton)
         WHERE singleton=1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .map(Some)
    .map_err(db)
}

/// Also upgrades a pre-queue installation, exactly once under the writer lock.
/// A crash before commit may leave an empty file. Never adopt any other file.
pub(in crate::server) fn initialize(config: &Config, tx: &Transaction<'_>) -> Result<()> {
    if identity(tx)?.is_some() {
        return Ok(());
    }
    let file = path(config);
    if let Err(e) = File::options().create_new(true).write(true).open(&file) {
        if e.kind() != std::io::ErrorKind::AlreadyExists
            || !file
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == 0)
        {
            return Err("server: unbound batch queue, restore the installation".into());
        }
    }
    tx.execute(
        "ATTACH DATABASE ? AS queue",
        [file.to_str().ok_or("batch queue: invalid path")?],
    )
    .map_err(db)?;
    for pragma in ["PRAGMA main.journal_mode", "PRAGMA queue.journal_mode"] {
        let mode = tx
            .query_row(pragma, [], |r| r.get::<_, String>(0))
            .map_err(db)?;
        if mode != "delete" {
            return Err("batch queue: require rollback journals for atomic initialization".into());
        }
    }
    tx.execute_batch(
        "CREATE TABLE tq_server_queue(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1), queue_id TEXT NOT NULL);
         CREATE TABLE queue.owner(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1), installation TEXT NOT NULL, queue_id TEXT NOT NULL);
         CREATE TABLE queue.tq_batch_queue(
            id TEXT PRIMARY KEY, key TEXT NOT NULL,
            state TEXT NOT NULL CHECK(state IN ('pending','published','failed')),
            body TEXT NOT NULL, _revision INTEGER NOT NULL UNIQUE CHECK(_revision > 0)
         );
         CREATE UNIQUE INDEX queue.tq_batch_queue_open
            ON tq_batch_queue(key) WHERE state <> 'failed';
         CREATE INDEX queue.tq_batch_queue_pending
            ON tq_batch_queue(_revision) WHERE state='pending';",
    ).map_err(db)?;
    tx.execute(
        "INSERT INTO tq_server_queue VALUES(1,?)",
        [uuid::Uuid::new_v4().simple().to_string()],
    )
    .map_err(db)?;
    tx.execute(
        "INSERT INTO queue.owner SELECT singleton, installation, queue_id
        FROM tq_server_state JOIN tq_server_queue USING(singleton)",
        [],
    )
    .map_err(db)?;
    Ok(())
}

fn revision(tx: &Transaction<'_>) -> Result<u64> {
    let revision: i64 = tx
        .query_row(
            "SELECT coalesce(max(_revision), 0) FROM tq_batch_queue",
            [],
            |r| r.get(0),
        )
        .map_err(db)?;
    u64::try_from(revision).map_err(|_| "batch queue: invalid revision".into())
}

pub(super) struct Local {
    config: Config,
    journal: Mutex<Option<Journal>>,
}

impl Local {
    pub(super) fn new(config: Config) -> Self {
        Self {
            config,
            journal: Mutex::new(None),
        }
    }

    fn journal(&self) -> Result<Journal> {
        let mut slot = lock(&self.journal);
        if let Some(journal) = &*slot {
            return Ok(journal.clone());
        }
        let journal = Journal::open(&self.config)?;
        if journal.read(identity)?.is_none() {
            journal.transaction(|tx| initialize(&self.config, tx))?;
        }
        *slot = Some(journal.clone());
        Ok(journal)
    }

    fn transaction<T>(
        &self,
        behavior: TransactionBehavior,
        action: impl FnOnce(&Transaction<'_>) -> Result<T>,
    ) -> Result<T> {
        self.journal()?.read(|control| {
            let (installation, queue) =
                identity(control)?.ok_or("batch queue: missing identity")?;
            let mut connection = Connection::open_with_flags(
                path(&self.config),
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )
            .map_err(db)?;
            connection
                .execute_batch("PRAGMA trusted_schema = OFF; PRAGMA synchronous = FULL;")
                .map_err(db)?;
            let tx = connection.transaction_with_behavior(behavior).map_err(db)?;
            tx.query_row(
                "SELECT 1 FROM owner WHERE singleton=1 AND installation=? AND queue_id=?",
                params![installation, queue],
                |_| Ok(()),
            )
            .map_err(|_| "batch queue: wrong installation")?;
            let result = action(&tx)?;
            tx.commit().map_err(db)?;
            Ok(result)
        })
    }
}

/// A process crash releases the source lock even if its last state is
/// checking. Files are stable per configured source, never per operation.
pub(super) fn acquire(config: &Config, source: &str) -> Result<Option<File>> {
    let digest = Sha256::digest(source.as_bytes());
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(
            config
                .journal
                .with_extension(format!("queue.{digest:x}.lock")),
        )
        .map_err(|_| "batch queue: cannot open source lock")?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(_) => Err("batch queue: cannot acquire source lock".into()),
    }
}

/// Receive another process's commit even if it dies before the HTTP reply.
/// Ignore reads, lock files and writes to the main journal.
pub(super) fn subscribe(
    config: &Config,
    signal: Arc<Notify>,
) -> notify::Result<RecommendedWatcher> {
    let queue = path(config);
    let journal = queue.with_extension("sqlite-journal");
    let mut watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        if result.is_err()
            || result.is_ok_and(|event| {
                !matches!(event.kind, EventKind::Access(_))
                    && event.paths.iter().any(|p| *p == queue || *p == journal)
            })
        {
            signal.notify_one();
        }
    })?;
    watcher.watch(
        config.journal.parent().expect("validated server directory"),
        RecursiveMode::NonRecursive,
    )?;
    Ok(watcher)
}

impl Store for Local {
    fn load(&self, filter: &str, value: &str) -> Result<(u64, Vec<Row>)> {
        let (condition, args) = match (filter, value) {
            ("id", value) if !value.is_empty() => ("id = ?", vec![value]),
            ("key", value) if !value.is_empty() => ("key = ? AND state <> 'failed'", vec![value]),
            ("refused", value) if hex(value, 64) => ("key = ? AND state = 'failed'", vec![value]),
            ("pending", "") => ("state = 'pending'", vec![]),
            _ => return Err("batch queue: invalid filter".into()),
        };
        self.transaction(TransactionBehavior::Deferred, |tx| {
            let revision = revision(tx)?;
            let mut query = tx
                .prepare(&format!(
                    "SELECT id, key, state, body FROM tq_batch_queue
                     WHERE {condition} ORDER BY _revision"
                ))
                .map_err(db)?;
            let rows = query
                .query_map(params_from_iter(args), |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })
                .map_err(db)?
                .collect::<rusqlite::Result<Vec<Row>>>()
                .map_err(db)?;
            Ok((revision, rows))
        })
    }

    fn put(&self, rev: u64, id: &str, key: &str, state: &str, body: &str) -> Result<bool> {
        if !hex(id, 32) || !hex(key, 64) || !matches!(state, "pending" | "published" | "failed") {
            return Err("batch queue: invalid record".into());
        }
        let next = rev
            .checked_add(1)
            .and_then(|n| i64::try_from(n).ok())
            .ok_or("batch queue: invalid revision")?;
        self.transaction(TransactionBehavior::Immediate, |tx| {
            if revision(tx)? != rev {
                return Ok(false);
            }
            let stored: Option<(String, String)> = tx
                .query_row(
                    "SELECT key, state FROM tq_batch_queue WHERE id = ?",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(db)?;
            // Final records are immutable; the index refuses a second open
            // attempt for the key and any attempt after its publication.
            let changed = match stored {
                None => tx.execute(
                    "INSERT INTO tq_batch_queue(id, key, state, body, _revision)
                     VALUES (?, ?, ?, ?, ?)",
                    params![id, key, state, body, next],
                ),
                Some((stored, open)) if stored == key && open == "pending" => tx.execute(
                    "UPDATE tq_batch_queue SET state = ?, body = ?, _revision = ? WHERE id = ?",
                    params![state, body, next, id],
                ),
                Some(_) => return Err("batch queue: final or foreign record".into()),
            };
            changed.map_err(db)?;
            Ok(true)
        })
    }
}
