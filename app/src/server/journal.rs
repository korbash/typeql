//! The SQLite installation is one directory. All instances use its one
//! journal and immutable generation addresses. Never hold a SQLite write
//! transaction while waiting for an external refresh process.
use super::{
    generation,
    writer::{self, db},
    Build, Config, Database, Result,
};
use rusqlite::{
    params, Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
};
use serde::{de::DeserializeOwned, Serialize};
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use typeql_protocol::refresh::{RefreshPlan, RefreshReceipt, SchemaProfile};

fn encode(v: &impl Serialize) -> Result<String> {
    serde_json::to_string(v).map_err(|_| "server: cannot encode record".into())
}

fn decode<T: DeserializeOwned>(v: &str) -> Result<T> {
    serde_json::from_str(v).map_err(|_| "server: invalid journal record".into())
}

pub fn pinned_generation(tx: &Transaction<'_>) -> Result<String> {
    tx.query_row(
        "SELECT release FROM tq_server_generation WHERE singleton=1",
        [],
        |r| r.get(0),
    )
    .map_err(db)
}

#[derive(Clone)]
pub struct Journal {
    config: Config,
    installation: String,
}

struct Pending {
    build: Build,
    release: String,
    plan: RefreshPlan,
    ticket: String,
}

impl Journal {
    pub fn initialize(config: &Config) -> Result<Self> {
        config.validate()?;
        if config.profile != SchemaProfile::Sqlite {
            return Err("server: local journal cannot fence Snowflake writers".into());
        }
        let dir = config
            .journal
            .parent()
            .ok_or("server: journal directory required")?;
        for entry in std::fs::read_dir(dir).map_err(|_| "server: cannot inspect installation")? {
            let item = entry.map_err(|_| "server: cannot inspect installation")?;
            let name = item.file_name();
            if name.to_string_lossy().starts_with("tq_release_")
                || name.to_string_lossy().starts_with("typeql-server.")
            {
                return Err("server: installation exists, do not overwrite state".into());
            }
        }
        File::options()
            .create_new(true)
            .write(true)
            .open(&config.journal)
            .map_err(|_| "server: cannot create new journal")?;
        let mut connection =
            Connection::open_with_flags(&config.journal, OpenFlags::SQLITE_OPEN_READ_WRITE)
                .map_err(db)?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db)?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS tq_server_state(
                singleton INTEGER PRIMARY KEY CHECK(singleton=1), installation TEXT UNIQUE NOT NULL,
                context TEXT NOT NULL, pinned TEXT, active TEXT
             );
             CREATE TABLE IF NOT EXISTS tq_server_generation(
                singleton INTEGER PRIMARY KEY CHECK(singleton=1), release TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS tq_server_reserved(release TEXT PRIMARY KEY);
             CREATE TABLE IF NOT EXISTS tq_server_operations(
                ticket TEXT PRIMARY KEY, cancelled INTEGER NOT NULL DEFAULT 0,
                release TEXT NOT NULL, plan_id TEXT NOT NULL, build TEXT NOT NULL,
                plan TEXT NOT NULL, receipt TEXT, CHECK(receipt IS NULL OR NOT cancelled)
             );
             CREATE UNIQUE INDEX IF NOT EXISTS tq_server_runs
                ON tq_server_operations(release, plan_id) WHERE NOT cancelled;
             CREATE UNIQUE INDEX IF NOT EXISTS tq_server_writer
                ON tq_server_operations((1)) WHERE receipt IS NULL AND NOT cancelled;",
        )
        .map_err(db)?;
        let context = encode(&(
            &config.project,
            &config.profile,
            &config.scope,
            &config.read_scope,
        ))?;
        tx.execute(
            "INSERT INTO tq_server_state(singleton, installation, context)
                VALUES(1,?,?) ON CONFLICT(singleton) DO NOTHING",
            params![uuid::Uuid::new_v4().to_string(), context],
        )
        .map_err(db)?;
        super::queue::initialize(config, &tx)?;
        tx.commit().map_err(db)?;
        Self::open(config)
    }

    /// Never CREATE or migrate on a normal start. Losing a mounted volume
    /// must stop the service instead of starting another installation.
    pub fn open(config: &Config) -> Result<Self> {
        config.validate()?;
        if config.profile != SchemaProfile::Sqlite {
            return Err("server: local journal cannot fence Snowflake writers".into());
        }
        let conn = Connection::open_with_flags(&config.journal, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|_| "server: journal unavailable, restore the installation")?;
        let context = encode(&(
            &config.project,
            &config.profile,
            &config.scope,
            &config.read_scope,
        ))?;
        let installation = conn
            .query_row(
                "SELECT installation FROM tq_server_state WHERE singleton=1 AND context=?",
                [context],
                |r| r.get(0),
            )
            .map_err(|_| "server: invalid journal, project, profile or database scope")?;
        Ok(Self {
            config: config.clone(),
            installation,
        })
    }

    pub fn transaction<T>(&self, action: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        self.checked(TransactionBehavior::Immediate, action)
    }

    /// A snapshot can coexist with a long publication. In particular probes
    /// and queue identity checks need no reservation of the release writer.
    pub(super) fn read<T>(&self, action: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        self.checked(TransactionBehavior::Deferred, action)
    }

    fn checked<T>(
        &self,
        behavior: TransactionBehavior,
        action: impl FnOnce(&Transaction<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut conn =
            Connection::open_with_flags(&self.config.journal, OpenFlags::SQLITE_OPEN_READ_WRITE)
                .map_err(db)?;
        conn.execute_batch("PRAGMA trusted_schema = OFF; PRAGMA synchronous = FULL;")
            .map_err(db)?;
        let tx = conn.transaction_with_behavior(behavior).map_err(db)?;
        tx.query_row(
            "SELECT 1 FROM tq_server_state WHERE singleton=1 AND installation=?",
            [&self.installation],
            |_| Ok(()),
        )
        .map_err(|_| "server: journal was replaced")?;
        let result = action(&tx)?;
        tx.commit().map_err(db)?;
        Ok(result)
    }

    pub fn current(tx: &Transaction<'_>) -> Result<Option<Build>> {
        let value: Option<String> = tx
            .query_row(
                "SELECT active FROM tq_server_state WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .map_err(db)?;
        value.as_deref().map(decode).transpose()
    }

    pub fn pinned(tx: &Transaction<'_>) -> Result<Option<Build>> {
        let value: Option<String> = tx
            .query_row(
                "SELECT pinned FROM tq_server_state WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .map_err(db)?;
        value.as_deref().map(decode).transpose()
    }

    pub fn active(&self) -> Result<Option<Build>> {
        self.transaction(Self::current)
    }

    /// Called under the target's writer lock. Check the generation before
    /// any merge or publication, including a reused physical database.
    pub(crate) fn verify_generation(&self, db: &Connection, generation: &str) -> Result<()> {
        writer::verify(db, &self.installation, generation)
    }

    pub fn path(&self) -> Result<PathBuf> {
        self.read(|tx| generation(&self.config, &pinned_generation(tx)?))
    }

    pub fn pin_main(&self, build: &Build) -> Result<()> {
        self.pin_main_with(build, |_| Ok(()))
    }

    pub fn pin_main_with(
        &self,
        build: &Build,
        pin: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<()> {
        self.pin_initial(build, pin, false, |path| Connection::open(path).map_err(db))
    }

    pub(super) fn pin_initial(
        &self,
        build: &Build,
        pin: impl FnOnce(&Transaction<'_>) -> Result<()>,
        adopting: bool,
        initialize: impl FnOnce(&Path) -> Result<Connection>,
    ) -> Result<()> {
        build.validate()?;
        self.transaction(|tx| {
            let pinned = Self::pinned(tx)?;
            if Self::current(tx)?.is_some()
                || pinned.as_ref().is_some_and(|b| adopting || b != build)
            {
                return Err("server: initial main is already pinned or opened".into());
            }
            Self::idle(tx)?;
            if pinned.is_none() {
                if adopting != super::adopt::pending(tx)? {
                    return Err("server: unfinished SQLite import, retry --adopt-sqlite".into());
                }
                let release = uuid::Uuid::new_v4().simple().to_string();
                tx.execute("INSERT INTO tq_server_generation VALUES (1,?)", [&release])
                    .map_err(db)?;
                tx.execute(
                    "UPDATE tq_server_state SET pinned=? WHERE singleton=1",
                    [encode(build)?],
                )
                .map_err(db)?;
                // Bootstrap alone may create an empty generation. Later opens
                // use read/write without CREATE, even after losing a mount.
                let path = generation(&self.config, &release)?;
                let initial = initialize(&path)?;
                writer::register_generation(tx, &initial, &release)?;
            }
            pin(tx)?;
            writer::reserve(&self.config, tx)
        })
    }

    /// The release manager verifies and writes its manifest and pointer in
    /// this same transaction. A main attestation alone never calls switch.
    pub fn switch(
        &self,
        expected: Option<&Build>,
        next: &Build,
        switch: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<()> {
        next.validate()?;
        self.transaction(|tx| {
            if Self::current(tx)?.as_ref() != expected
                || (expected.is_none() && Self::pinned(tx)?.as_ref() != Some(next))
            {
                return Err("server: stale release predecessor or unpinned initial build".into());
            }
            Self::idle(tx)?;
            switch(tx)?;
            writer::reserve(&self.config, tx)?;
            tx.execute(
                "UPDATE tq_server_state SET active=?,pinned=NULL WHERE singleton=1",
                [encode(next)?],
            )
            .map_err(db)?;
            Ok(())
        })
    }

    pub(super) fn idle(tx: &Transaction<'_>) -> Result<()> {
        if Self::pending(tx)?.is_some() {
            return Err("server: unresolved refresh, recover before changing writers".into());
        }
        Ok(())
    }

    fn pending(tx: &Transaction<'_>) -> Result<Option<Pending>> {
        let row: Option<(String, String, String, String, String)> = tx.query_row(
            "SELECT release, plan_id, build, plan, ticket FROM tq_server_operations WHERE receipt IS NULL AND NOT cancelled",
            [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).optional().map_err(db)?;
        let Some((release, id, build, plan, ticket)) = row else {
            return Ok(None);
        };
        let build: Build = decode(&build)?;
        let plan: RefreshPlan = decode(&plan)?;
        if id != plan.plan_id
            || release != pinned_generation(tx)?
            || Self::current(tx)?.or(Self::pinned(tx)?).as_ref() != Some(&build)
        {
            return Err("server: unresolved operation belongs to another release".into());
        }
        Ok(Some(Pending {
            build,
            plan,
            release,
            ticket,
        }))
    }

    fn validate(&self, plan: &RefreshPlan, release: &str, database: &impl Database) -> Result<()> {
        plan.validate()?;
        if plan.request.scope.as_ref() != Some(&self.config.scope)
            || plan.request.dialect != self.config.profile.as_str()
            || plan.request.discovery.is_none()
            || !plan.action.executable()
            || database.path() != generation(&self.config, release)?
        {
            return Err(
                "server: require executable plan for the selected scope and generation".into(),
            );
        }
        Ok(())
    }

    // A pass can span several transactions, and batches commit in another
    // file. The lock drains both without holding a SQLite transaction.
    // The FIFO report is the only durable pause state.
    fn admission_file(&self) -> Result<File> {
        File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.config.journal.with_extension("increments"))
            .map_err(|_| "server: cannot open increment admission lock".into())
    }

    pub(super) fn admit_increment(&self) -> Result<Option<File>> {
        let file = self.admission_file()?;
        match file.try_lock_shared() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(_) => Err("server: cannot admit increments".into()),
        }
    }

    pub(super) fn drain_increments(&self) -> Result<File> {
        let file = self.admission_file()?;
        file.lock().map_err(|_| "deploy: cannot drain increments")?;
        Ok(file)
    }

    // The local lock avoids mistaking a live Execute for a crashed one.
    // Fencing happens independently in the database, including a child
    // process that outlives its parent and no longer holds the file lock.
    fn process_lock(&self) -> Result<Option<File>> {
        let file = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.config.journal.with_extension("writer"))
            .map_err(|_| "server: cannot open writer lock")?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(_) => Err("server: cannot acquire writer lock".into()),
        }
    }

    /// Insert before Execute. Only the inserter sends Execute. Every other
    /// participant, including a retry of an acknowledged run, uses Recover.
    pub fn execute(
        &self,
        build: &Build,
        plan: &RefreshPlan,
        database: &impl Database,
    ) -> Result<RefreshReceipt> {
        self.execute_with(build, plan, database, |_| Ok(()))
    }

    /// Check the caller's pinned manifest in the same transaction that
    /// registers the ticket. A deployment cannot interleave these steps.
    pub fn execute_with(
        &self,
        build: &Build,
        plan: &RefreshPlan,
        database: &impl Database,
        verify: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<RefreshReceipt> {
        let _writer = self.process_lock()?.ok_or("server: refresh in progress")?;
        let ticket = uuid::Uuid::new_v4().to_string();
        let (release, inserted) = self.transaction(|tx| {
            verify(tx)?;
            writer::open(&self.config, tx)?;
            let release = pinned_generation(tx)?;
            self.validate(plan, &release, database)?;
            if plan.compiler != typeql_core::ENGINE_HASH
                || Self::current(tx)?.or(Self::pinned(tx)?).as_ref() != Some(build)
            {
                return Err("server: stale refresh build".into());
            }
            let inserted = tx.execute(
                "INSERT INTO tq_server_operations(ticket,release, plan_id, build, plan) VALUES (?,?,?,?,?)
                 ON CONFLICT(release,plan_id) WHERE NOT cancelled DO NOTHING",
                params![ticket, release, plan.plan_id, encode(build)?, encode(plan)?],
            ).map_err(db)?;
            if inserted == 0 {
                Self::check_record(tx, &release, build, plan)?;
            }
            Ok((release, inserted == 1))
        })?;
        let receipt = if inserted {
            match database.dispatch(plan, &ticket) {
                Ok(receipt) => receipt,
                Err(error) => {
                    // A committed but unreadable reply stays pending. A
                    // proved rollback frees the queue with a failed record.
                    self.cancel_if_absent(database, plan, &ticket)?;
                    return Err(error);
                }
            }
        } else {
            Self::lookup(database, plan)?
        };
        self.finish(&release, build, plan, receipt)
    }

    fn lookup(database: &impl Database, plan: &RefreshPlan) -> Result<RefreshReceipt> {
        let (saved, receipt) = database.recover(plan)?;
        if saved != *plan {
            return Err("server: recovered a different refresh plan".into());
        }
        Ok(receipt)
    }

    fn check_record(
        tx: &Transaction<'_>,
        release: &str,
        build: &Build,
        plan: &RefreshPlan,
    ) -> Result<Option<RefreshReceipt>> {
        let saved: Option<String> = tx
            .query_row(
                "SELECT receipt FROM tq_server_operations
                WHERE release=? AND plan_id=? AND build=? AND plan=? AND NOT cancelled",
                params![release, plan.plan_id, encode(build)?, encode(plan)?],
                |r| r.get(0),
            )
            .map_err(db)?;
        saved.as_deref().map(decode).transpose()
    }

    fn finish(
        &self,
        release: &str,
        build: &Build,
        plan: &RefreshPlan,
        receipt: RefreshReceipt,
    ) -> Result<RefreshReceipt> {
        plan.accept(&receipt)?;
        self.transaction(|tx| {
            let current = writer::open(&self.config, tx)?;
            let (stored_plan, stored_receipt): (String, String) = current.query_row(
                "SELECT plan,receipt FROM _tq_runs WHERE plan_id=?",
                [&plan.plan_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            ).map_err(db)?;
            if decode::<RefreshPlan>(&stored_plan)? != *plan
                || decode::<RefreshReceipt>(&stored_receipt)? != receipt
            {
                return Err("server: SQLite publication differs from the adapter response".into());
            }
            if let Some(previous) = Self::check_record(tx, release, build, plan)? {
                if previous != receipt {
                    return Err("server: recovered receipt differs from original".into());
                }
            } else {
                if release != pinned_generation(tx)?
                    || Self::current(tx)?.or(Self::pinned(tx)?).as_ref() != Some(build)
                {
                    return Err("server: stale refresh completion".into());
                }
                tx.execute("UPDATE tq_server_operations SET receipt=? WHERE release=? AND plan_id=? AND NOT cancelled",
                    params![encode(&receipt)?, release, plan.plan_id]).map_err(db)?;
            }
            Ok(receipt)
        })
    }

    // Prove absence and revoke the ticket while holding the same generation
    // lock as Execute. A child already writing must commit or roll back
    // first. Any later child sees the revocation before its first write.
    fn cancel_if_absent(
        &self,
        database: &impl Database,
        plan: &RefreshPlan,
        ticket: &str,
    ) -> Result<bool> {
        let mut target = self.transaction(|tx| {
            self.validate(plan, &pinned_generation(tx)?, database)?;
            writer::open(&self.config, tx)
        })?;
        let guard = target
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db)?;
        let has_runs = guard
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='_tq_runs')",
                [],
                |r| r.get::<_, bool>(0),
            )
            .map_err(db)?;
        if has_runs
            && guard
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM _tq_runs WHERE plan_id=?)",
                    [&plan.plan_id],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(db)?
        {
            return Ok(false);
        }
        self.transaction(|tx| {
            let count = tx
                .execute(
                    "UPDATE tq_server_operations SET cancelled=1
                WHERE ticket=? AND plan_id=? AND receipt IS NULL AND NOT cancelled",
                    params![ticket, plan.plan_id],
                )
                .map_err(db)?;
            Ok(count == 1)
        })
    }

    pub fn recover(&self, database: &impl Database) -> Result<()> {
        self.read(|tx| writer::open(&self.config, tx).map(drop))?;
        let Some(_writer) = self.process_lock()? else {
            return Ok(());
        };
        if let Some(pending) = self.read(Self::pending)? {
            self.validate(&pending.plan, &pending.release, database)?;
            let receipt = match Self::lookup(database, &pending.plan) {
                Ok(receipt) => receipt,
                Err(error) => {
                    self.cancel_if_absent(database, &pending.plan, &pending.ticket)?;
                    return Err(error);
                }
            };
            self.finish(&pending.release, &pending.build, &pending.plan, receipt)?;
        }
        Ok(())
    }
}

/// Operator-only local diagnostics. No SQL, credentials, loader requests
/// or raw adapter errors are returned.
pub fn status(config: &Config) -> Result<serde_json::Value> {
    let journal = Journal::open(config)?;
    journal.transaction(|tx| {
        let active = Journal::current(tx)?;
        let pinned = Journal::pinned(tx)?;
        let pending = Journal::pending(tx)?;
        // These are installation-wide records. Read each operation's own
        // build and release rather than attributing it to today's pointer.
        let latest = |sql: &str| -> Result<Option<(String, String, String)>> {
            let row = tx
                .query_row(sql, [], |r| {
                    Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?))
                })
                .optional()
                .map_err(db)?;
            let Some((build, release, data)) = row else {
                return Ok(None);
            };
            Ok(Some((decode::<Build>(&build)?.build_id, release, data)))
        };
        let success = latest(
            "SELECT build, release, receipt FROM tq_server_operations WHERE receipt IS NOT NULL
             ORDER BY rowid DESC LIMIT 1",
        )?;
        let last_success = match success {
            Some((build, release, data)) => {
                let r = decode::<RefreshReceipt>(&data)?;
                Some(serde_json::json!({
                    "build_id":build, "release_id":release,
                    "target":r.definition.target, "plan_id":r.plan_id, "completed_at":r.completed_at
                }))
            }
            None => None,
        };
        let cancelled = latest(
            "SELECT build, release, plan_id FROM tq_server_operations WHERE cancelled
             ORDER BY rowid DESC LIMIT 1",
        )?;
        Ok(serde_json::json!({
            "project": config.project, "active":active, "pinned":pinned,
            "increments_paused": super::deploy::paused(tx)?,
            "adoption_pending":super::adopt::pending(tx)?,
            "scheduler":super::scheduler::status(tx,config)?,
            "pending":pending.map(|p|p.plan.plan_id),
            "last_success":last_success,
            "last_failure":cancelled.map(|(build, release, id)|serde_json::json!({
                "build_id":build, "release_id":release,
                "plan_id":id, "reason":"no_committed_publication"
            }))
        }))
    })
}
