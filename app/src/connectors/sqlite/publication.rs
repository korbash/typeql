//! One writer reservation covers the source, BATCHES and the
//! destination snapshot used for checks. Both files commit together.
//! The caller holds the separate release journal reservation throughout.
use super::*;
use discovery::states::observe;
use publish::{PublishReply, PublishRequest, Violation};
use rusqlite::Transaction;
use states::instant;

fn rejected(request: &PublishRequest, error: &str) -> PublishReply {
    request.rejected(Violation {
        error: error.into(),
        ..Default::default()
    })
}

fn check_error(
    request: &PublishRequest,
    error: Box<dyn std::error::Error>,
) -> Result<PublishReply> {
    if let Some(check) = error.downcast_ref::<jobs::FailedCheck>() {
        return Ok(request.rejected(check.violation.clone()));
    }
    let text = error.to_string();
    if text.starts_with("registry: ") || text.starts_with("check: ") {
        return Ok(rejected(request, "invalid delivery, content or format"));
    }

    if text.starts_with("stale: ") {
        return Ok(PublishReply::Conflict);
    }
    Err(error)
}

// SQLite has no per-table roles. Catch late DML by ordinary cooperating
// connections. The installation must still keep the schema and file itself
// under trusted ownership, including REPLACE and table recreation.
fn freeze(tx: &Transaction, registry: &Address, source: &Address) -> Result<()> {
    let schema = quote(&registry.database);
    let batches = quote(&registry.table);
    let protect = |table: &str, action: &str, condition: &str| -> Result<()> {
        let id = fingerprint(&(registry, table, action));
        tx.execute_batch(&format!(
            "CREATE TRIGGER IF NOT EXISTS {schema}._tq_frozen_{id}
                BEFORE {action} ON {} WHEN {condition}
                BEGIN SELECT RAISE(ABORT,'immutable published batch'); END;",
            quote(table)
        ))?;
        Ok(())
    };
    tx.execute_batch(&format!(
        "CREATE INDEX IF NOT EXISTS {schema}._tq_by_source
        ON {batches}(source COLLATE NOCASE,batch_id)"
    ))?;
    // Scope the barrier to the published numbers, the next batch stays open.
    let name = source.scan().replace('\'', "''");
    for (event, test) in [
        ("INSERT", "batch_id=NEW._batch_id"),
        ("DELETE", "batch_id=OLD._batch_id"),
        ("UPDATE", "batch_id IN (OLD._batch_id,NEW._batch_id)"),
    ] {
        protect(
            &source.table,
            event,
            &format!("EXISTS(SELECT 1 FROM {batches} WHERE source='{name}' AND {test})"),
        )?;
    }
    for event in ["INSERT", "UPDATE", "DELETE"] {
        let alias = if event == "INSERT" { "NEW" } else { "OLD" };
        protect(
            &registry.table,
            event,
            &format!("EXISTS(SELECT 1 FROM _tq_published WHERE source={alias}.source)"),
        )?;
        protect("_tq_published", event, "1")?;
    }
    Ok(())
}

#[cfg(test)]
thread_local! {pub(super) static VM_STEPS:std::cell::RefCell<Option<std::sync::Arc<std::sync::atomic::AtomicUsize>>>=const{std::cell::RefCell::new(None)};}
impl Settings {
    pub(super) fn check_atomic(&self, db: &Connection, d: &Definition) -> Result<()> {
        for database in [
            "main",
            self.registry.database.as_str(),
            d.address.database.as_str(),
        ] {
            let mode: String = db.query_row(
                &format!("PRAGMA {}.journal_mode", quote(database)),
                [],
                |r| r.get(0),
            )?;
            if !matches!(mode.as_str(), "delete" | "truncate" | "persist") {
                return Err("refresh: atomic SQLite publication requires rollback journals in all databases".into());
            }
        }
        Ok(())
    }

    pub(super) fn coordinator(&self) -> Result<Connection> {
        configure(Connection::open(
            self.path.with_extension("coordinator.sqlite"),
        )?)
    }

    fn open_raw(&self) -> Result<Connection> {
        // Multi-file atomic commit needs a disk-backed main database and rollback journals.
        let db = self.coordinator()?;
        let raw = self.raw.as_deref().ok_or("missing source")?;
        let path = raw.canonicalize()?;
        if self.path.try_exists()? && self.path.canonicalize()? == path {
            return Err("raw and managed databases must be separate".into());
        }
        let name = &self.registry.database;
        db.execute(
            "ATTACH DATABASE ? AS ?",
            params![sqlite_uri(&path, "rw")?, name],
        )?;
        db.execute_batch(&format!("PRAGMA {}.synchronous=FULL", quote(name)))?;
        // Never allow supplier-defined triggers to turn a manifest append
        // into a mutation of the already checked raw rows or managed data.
        db.set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER,
            false,
        )?;
        Ok(db)
    }

    /// Check the exact rows of the supplier's public manifest, independently
    /// of the saved receipt. A truncated/deleted manifest cannot be replayed.
    fn matches(&self, db: &Connection, source: &str, batch: &Batch) -> Result<bool> {
        let at = instant(batch)?;
        Ok(db.query_row(&format!("SELECT count(*)=1 FROM {} WHERE source=? AND batch_id=? AND breaking=? AND published_at=? AND rows=?", table(&self.registry)),params![source,batch.batch_id,batch.breaking,at,batch.rows],|r|r.get(0))?)
    }

    /// Resolve uncertain outcomes before consulting the *current* contract.
    /// Access scope, public manifest, request and the number of raw rows must
    /// still match the immutable receipt in the same SQLite transaction.
    pub fn replay_batch(&self, request: &PublishRequest) -> Result<Option<PublishReply>> {
        let mut db = self.open_raw()?;
        let tx = db.transaction()?;
        self.existing(&tx, request)
    }

    pub fn accepted(&self, source: &str, batch_id: u64) -> Result<bool> {
        let db = self.open_raw()?;
        Ok(db.query_row(
            &format!(
                "SELECT count(*)=1 FROM {} WHERE source=? AND batch_id=?",
                table(&self.registry)
            ),
            params![source, batch_id],
            |row| row.get(0),
        )?)
    }

    /// Recover a synchronous correction from the public manifest and the
    /// immutable server receipt, even if its row counts differ from a failed
    /// attempt. This does not publish or change the queue.
    pub fn confirmed_batch(&self, source: &str, generation: &str, batch_id: u64) -> Result<bool> {
        let mut db = self.open_raw()?;
        let tx = db.transaction()?;
        let database = &self.registry.database;
        if !storage::exists(&tx, database, "_tq_published")? {
            return Ok(false);
        }
        let record: Option<String> = tx
            .query_row(
                &format!(
                    "SELECT manifest FROM {}._tq_published WHERE source=? AND batch_id=?",
                    quote(database)
                ),
                params![source, batch_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(record) = record else {
            return Ok(false);
        };
        let batch: Batch = serde_json::from_str(&record)?;
        let request = PublishRequest {
            source: source.into(),
            generation: generation.into(),
            batch_id,
            breaking: batch.breaking,
            rows: batch.rows,
        };
        Ok(matches!(
            self.existing(&tx, &request)?,
            Some(PublishReply::Published { .. })
        ))
    }

    fn input(&self, source: &str) -> Result<Address> {
        let database = &self.registry.database;
        let table = source
            .strip_prefix(database.as_str())
            .and_then(|name| name.strip_prefix('.'))
            .ok_or("unexpected supplier database")?;
        Ok(Address {
            database: database.clone(),
            table: table.into(),
        })
    }

    fn existing(&self, db: &Connection, request: &PublishRequest) -> Result<Option<PublishReply>> {
        let database = &self.registry.database;
        let schema = quote(database);
        let source = &request.source;
        let id = request.batch_id;
        if storage::exists(db, database, "_tq_published")? {
            let record: Option<(String, String)> = db.query_row(
                &format!("SELECT manifest,owner FROM {schema}._tq_published WHERE source=? AND batch_id=?"),
                params![source, id], |row| Ok((row.get(0)?, row.get(1)?))
            ).optional()?;
            if let Some((manifest, owner)) = record {
                let batch: Batch = serde_json::from_str(&manifest)?;
                let Ok(reply) = request.published(&batch, instant(&batch)?) else {
                    return Ok(Some(PublishReply::Conflict));
                };
                if owner != fingerprint(&(&self.scope, &request.generation))
                    || !self.matches(db, source, &batch)?
                {
                    return Ok(Some(PublishReply::Conflict));
                }
                let time = Duration::new(batch.published_at, batch.published_at_nanos);
                let actual = observe(db, &self.input(source)?, request, time)?;
                return Ok(Some(if actual == batch {
                    reply
                } else {
                    PublishReply::Conflict
                }));
            }
        }
        let last: u64 = db.query_row(
            &format!(
                "SELECT ifnull(max(batch_id),0) FROM {} WHERE source=? COLLATE NOCASE",
                table(&self.registry)
            ),
            [source],
            |row| row.get(0),
        )?;
        if id > last.saturating_add(1) {
            return Ok(Some(request.missing_predecessor()));
        }
        Ok((last.checked_add(1) != Some(id)).then_some(PublishReply::Conflict))
    }

    pub(super) fn record_batches(
        &self,
        tx: &Connection,
        bound: &Discovery,
        d: &Definition,
    ) -> Result<()> {
        let Some(input) = bound.intervals.iter().find(|i| !i.batches.is_empty()) else {
            return Ok(());
        };
        let source = &input.to.address;
        let registry = &self.registry;
        let state_key = keys(d, |name| format!("{} COLLATE BINARY", quote(name)), ", ");
        tx.execute_batch(&format!(
            "CREATE INDEX IF NOT EXISTS {}._tq_source_{} ON {}(_batch_id,{state_key})",
            quote(&registry.database),
            fingerprint(&(registry, source)),
            quote(&source.table)
        ))?;
        // A supplier's UNIQUE ... ON CONFLICT IGNORE/REPLACE must not lose
        // a manifest when different participants use the same batch number.
        let sql = format!(
            "INSERT OR ABORT INTO {} (source,batch_id,breaking,published_at,rows) VALUES(?,?,?,?,?)",
            table(registry)
        );
        for batch in &input.batches {
            let inserted = tx.execute(
                &sql,
                params![
                    source.scan(),
                    batch.batch_id,
                    batch.breaking,
                    instant(batch)?,
                    batch.rows
                ],
            )?;
            if inserted != 1 {
                return Err("registry: could not record the complete batch manifest".into());
            }
        }
        Ok(())
    }

    fn append(
        &self,
        tx: &Transaction,
        request: &PublishRequest,
        b: &Batch,
        contract: &str,
    ) -> Result<PublishReply> {
        let at = instant(b)?;
        let reply = request.published(b, at.clone())?;
        let schema = quote(&self.registry.database);
        tx.execute(
            &format!("INSERT INTO {schema}._tq_published VALUES(?,?,?,?,?)"),
            params![
                request.source,
                b.batch_id,
                fingerprint(&(&self.scope, &request.generation)),
                contract,
                serde_json::to_string(b)?
            ],
        )?;
        if !self.matches(tx, &request.source, b)? {
            return Err("supplier registry did not preserve the manifest".into());
        }
        Ok(reply)
    }

    pub fn publish_batch(
        &self,
        request: &PublishRequest,
        contract: &str,
        candidate: &RefreshPlan,
        owner: (&str, &str),
        bind: impl FnOnce(Discovery) -> std::result::Result<RefreshPlan, String>,
    ) -> Result<PublishReply> {
        let d = &candidate.definition;
        candidate.validate()?;
        storage::validate(d)?;
        let input = d.input.as_ref().ok_or("missing supplier")?;
        if candidate.request.dialect != "sqlite"
            || candidate.request.scope.as_ref() != Some(&self.scope)
            || candidate.request.discovery.is_some()
            || d.history.is_none()
            || input.scan() != request.source
            || self.registry.database != input.database
            || !request.valid()
            || contract.is_empty()
        {
            return Err("unexpected publication contract".into());
        }
        let mut db = self.open_raw()?;
        #[cfg(test)]
        VM_STEPS.with(|meter| -> Result<()> {
            if let Some(work) = meter.borrow().clone() {
                db.progress_handler(
                    100,
                    Some(move || {
                        work.fetch_add(100, std::sync::atomic::Ordering::Relaxed) > 100_000
                    }),
                )?;
            }
            Ok(())
        })?;
        db.execute(
            "ATTACH DATABASE ? AS ?",
            params![sqlite_uri(&self.path, "rw")?, d.address.database],
        )?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(done) = self.existing(&tx, request)? {
            return Ok(done);
        }
        self.check_atomic(&tx, d)?;
        // The destination may have disappeared or been substituted since the
        // last health probe. Attest the attached file under its write lock.
        tx.query_row(
            &format!(
                "SELECT 1 FROM {}._tq_server_generation
            WHERE singleton=1 AND installation=? AND release=?",
                quote(&d.address.database)
            ),
            params![owner.0, owner.1],
            |_| Ok(()),
        )?;
        let time = now()?;
        let batch = observe(&tx, input, request, time)?;
        if request.published(&batch, instant(&batch)?).is_err() {
            return Ok(rejected(request, "unexpected number of rows"));
        }
        let schema = quote(&self.registry.database);
        tx.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS {schema}._tq_published(
             source TEXT NOT NULL,batch_id INTEGER NOT NULL,owner TEXT NOT NULL,contract TEXT NOT NULL,
             manifest TEXT NOT NULL,PRIMARY KEY(source,batch_id)) STRICT;"))?;
        storage::initialize(&tx, d)?;
        let state = match pins::discover_on(&tx, candidate, self, time.as_secs(), Some(&batch)) {
            Ok(d) => d,
            Err(error) => return check_error(request, error),
        };
        let plan = bind(state.clone())?;
        plan.validate()?;
        if plan.definition != *d
            || plan.request.discovery.as_ref() != Some(&state)
            || plan.action != Action::Ingest
        {
            return Ok(PublishReply::Conflict);
        }
        freeze(&tx, &self.registry, input)?;
        if let Err(error) =
            self.accept_in_transaction(&tx, std::slice::from_ref(&plan), Instant::now())
        {
            return check_error(request, error);
        }
        let reply = self.append(&tx, request, &batch, contract)?;
        tx.commit()?;
        Ok(reply)
    }
}
