//! One writer reservation covers the source, SCHEMAS, BATCHES and the
//! destination snapshot used for checks. Only the supplier file changes.
//! The caller holds the separate release journal reservation throughout.
use super::*;
use discovery::states::{observe, Draft};
use publish::{PublishReply, PublishRequest, Violation};
use rusqlite::Transaction;

fn instant(batch: &HistoryBatch) -> Result<String> {
    Ok(
        chrono::DateTime::from_timestamp(batch.published_at.try_into()?, batch.published_at_nanos)
            .ok_or("invalid batch time")?
            .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
    )
}

fn kind(batch: &HistoryBatch) -> &'static str {
    match batch.kind {
        BatchKind::Snapshot => "snapshot",
        BatchKind::Delta => "delta",
    }
}

fn versions(batch: &HistoryBatch) -> Result<String> {
    Ok(serde_json::to_string(
        &batch.parts.iter().map(|p| p.version).collect::<Vec<_>>(),
    )?)
}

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
fn freeze(tx: &Transaction, registry: &Address, source: &str) -> Result<()> {
    let schema = quote(&registry.database);
    let batches = quote(&registry.table);
    let mut names = tx.prepare(&format!(
        "SELECT DISTINCT input_table FROM {schema}.SCHEMAS WHERE source=?"
    ))?;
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
    for table in names.query_map([source], |r| r.get::<_, String>(0))? {
        let table = table?;
        // Each physical table belongs to exactly one supplier. Scope the
        // barrier to its own published numbers, including omitted parts.
        let name = table.replace('\'', "''");
        for (event, test) in [
            ("INSERT", "b.batch_id=NEW._batch_id"),
            ("DELETE", "b.batch_id=OLD._batch_id"),
            ("UPDATE", "b.batch_id IN (OLD._batch_id,NEW._batch_id)"),
        ] {
            protect(
                &table,
                event,
                &format!(
                    "EXISTS(SELECT 1 FROM SCHEMAS s JOIN {batches} b ON b.source=s.source
                    WHERE s.input_table='{name}' COLLATE NOCASE AND {test})"
                ),
            )?;
        }
    }
    for event in ["INSERT", "UPDATE", "DELETE"] {
        let alias = if event == "INSERT" { "NEW" } else { "OLD" };
        protect(
            &registry.table,
            event,
            &format!("EXISTS(SELECT 1 FROM _tq_published WHERE source={alias}.source)"),
        )?;
        protect("_tq_published", event, "1")?;
        let used = format!(
            "EXISTS(SELECT 1 FROM {batches} WHERE source={alias}.source
                    AND schema_version={alias}.schema_version)"
        );
        protect("SCHEMAS", event, &used)?;
    }
    Ok(())
}

impl Settings {
    fn open_raw(&self) -> Result<Connection> {
        let db = connection()?;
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
    fn matches(&self, db: &Connection, source: &str, batch: &HistoryBatch) -> Result<bool> {
        let at = instant(batch)?;
        let list = versions(batch)?;
        let mut query = db.prepare(&format!(
            "SELECT source,batch_id,version,schema_version,kind,
            breaking,published_at,parts,rows,content_hash FROM {}
            WHERE source=? COLLATE NOCASE AND batch_id=? ORDER BY version",
            table(&self.registry)
        ))?;
        let mut rows = query.query(params![source, batch.batch_id])?;
        for p in &batch.parts {
            let Some(row) = rows.next()? else {
                return Ok(false);
            };
            if row.get_ref(0)?.as_str().ok() != Some(source)
                || row.get::<_, u64>(1).ok() != Some(batch.batch_id)
                || row.get::<_, u64>(2).ok() != Some(p.version)
                || row.get::<_, u64>(3).ok() != Some(p.schema_version)
                || row.get_ref(4)?.as_str().ok() != Some(kind(batch))
                || row.get::<_, i64>(5).ok() != Some(i64::from(batch.breaking))
                || row.get_ref(6)?.as_str().ok() != Some(at.as_str())
                || row.get_ref(7)?.as_str().ok() != Some(list.as_str())
                || row.get::<_, u64>(8).ok() != Some(p.rows)
                || row.get_ref(9)?.as_str().ok() != Some(p.content_hash.as_str())
            {
                return Ok(false);
            }
        }
        Ok(rows.next()?.is_none())
    }

    /// Resolve uncertain outcomes before consulting the *current* contract.
    /// Access scope, public manifest, request, layouts and raw contents must
    /// still match the immutable receipt in the same SQLite transaction.
    pub fn replay_batch(&self, request: &PublishRequest) -> Result<Option<PublishReply>> {
        let mut db = self.open_raw()?;
        let tx = db.transaction()?;
        self.existing(&tx, request)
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
        let batch: HistoryBatch = serde_json::from_str(&record)?;
        let request = PublishRequest {
            source: source.into(),
            generation: generation.into(),
            batch_id,
            kind: batch.kind,
            breaking: batch.breaking,
            parts: batch
                .parts
                .into_iter()
                .map(|p| publish::RequestedPart {
                    version: p.version,
                    schema_version: p.schema_version,
                    expected_rows: p.rows,
                })
                .collect(),
        };
        Ok(matches!(
            self.existing(&tx, &request)?,
            Some(PublishReply::Published { .. })
        ))
    }

    fn existing(&self, db: &Connection, request: &PublishRequest) -> Result<Option<PublishReply>> {
        let database = &self.registry.database;
        let schema = quote(database);
        let source = &request.source;
        let id = request.batch_id;
        if storage::exists(db, database, "_tq_published")? {
            let record: Option<(String, String, String)> = db.query_row(
                &format!("SELECT manifest,formats,owner FROM {schema}._tq_published WHERE source=? AND batch_id=?"),
                params![source, id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            ).optional()?;
            if let Some((manifest, formats, owner)) = record {
                let batch: HistoryBatch = serde_json::from_str(&manifest)?;
                let Ok(reply) = request.published(&batch, instant(&batch)?) else {
                    return Ok(Some(PublishReply::Conflict));
                };
                if owner != fingerprint(&(&self.scope, &request.generation))
                    || !self.matches(db, source, &batch)?
                {
                    return Ok(Some(PublishReply::Conflict));
                }
                let time = Duration::new(batch.published_at, batch.published_at_nanos);
                match observe(db, &self.registry, request, time) {
                    Ok(actual)
                        if actual.batch == batch
                            && serde_json::to_string(&actual.formats)? == formats =>
                    {
                        return Ok(Some(reply))
                    }
                    Err(error) if !error.to_string().starts_with("registry: ") => {
                        return Err(error)
                    }
                    _ => return Ok(Some(PublishReply::Conflict)),
                }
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
        Ok((last.checked_add(1) != Some(id)).then_some(PublishReply::Conflict))
    }

    /// Prior accepted deliveries are checked against the destination catalogue
    /// by ordinary discovery. For the unaccepted suffix, verify the original
    /// server receipt as well. A legacy producer must drain before handover.
    fn check_suffix(
        &self,
        db: &Connection,
        request: &PublishRequest,
        state: &Discovery,
    ) -> Result<bool> {
        let h = state.history.as_ref().ok_or("missing history")?;
        let schema = quote(&self.registry.database);
        for b in h
            .batches
            .iter()
            .take_while(|b| b.batch_id < request.batch_id)
        {
            let known: bool = db.query_row(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM {schema}._tq_published
                    WHERE source=? AND batch_id=? AND owner=? AND manifest=? AND formats=?)"
                ),
                params![
                    request.source,
                    b.batch_id,
                    fingerprint(&(&self.scope, &request.generation)),
                    serde_json::to_string(b)?,
                    states::encoded_formats(b, &h.formats)?
                ],
                |row| row.get(0),
            )?;
            if !known {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn append(
        &self,
        tx: &Transaction,
        request: &PublishRequest,
        draft: &Draft,
        contract: &str,
    ) -> Result<PublishReply> {
        let b = &draft.batch;
        let at = instant(b)?;
        let reply = request.published(b, at.clone())?;
        let parts = versions(b)?;
        let schema = quote(&self.registry.database);
        for p in &b.parts {
            if tx.execute(
                &format!(
                    "INSERT INTO {} (source,batch_id,version,schema_version,kind,
                breaking,published_at,parts,rows,content_hash) VALUES(?,?,?,?,?,?,?,?,?,?)",
                    table(&self.registry)
                ),
                params![
                    request.source,
                    b.batch_id,
                    p.version,
                    p.schema_version,
                    kind(b),
                    b.breaking,
                    at,
                    parts,
                    p.rows,
                    p.content_hash
                ],
            )? != 1
            {
                return Err("incomplete batch publication".into());
            }
        }
        tx.execute(
            &format!("INSERT INTO {schema}._tq_published VALUES(?,?,?,?,?,?)"),
            params![
                request.source,
                b.batch_id,
                fingerprint(&(&self.scope, &request.generation)),
                contract,
                serde_json::to_string(b)?,
                serde_json::to_string(&draft.formats)?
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
        db.execute(
            "ATTACH DATABASE ? AS ?",
            params![sqlite_uri(&self.path, "rw")?, d.address.database],
        )?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(done) = self.existing(&tx, request)? {
            return Ok(done);
        }
        for database in [&self.registry.database, &d.address.database] {
            let mode: String = tx.query_row(
                &format!("PRAGMA {}.journal_mode", quote(database)),
                [],
                |r| r.get(0),
            )?;
            if !matches!(mode.as_str(), "delete" | "truncate" | "persist" | "wal") {
                return Err("unsupported transaction mode".into());
            }
        }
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
        if request.batch_id == 1 && request.kind != BatchKind::Snapshot {
            return Ok(rejected(request, "first batch must be a snapshot"));
        }
        let time = now()?;
        let mut draft = match observe(&tx, &self.registry, request, time) {
            Ok(draft) => draft,
            Err(error) => return check_error(request, error),
        };
        if request
            .published(&draft.batch, instant(&draft.batch)?)
            .is_err()
        {
            return Ok(rejected(request, "unexpected number of rows"));
        }
        let schema = quote(&self.registry.database);
        tx.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS {schema}._tq_published(
             source TEXT NOT NULL,batch_id INTEGER NOT NULL,owner TEXT NOT NULL,contract TEXT NOT NULL,
             manifest TEXT NOT NULL,formats TEXT NOT NULL,PRIMARY KEY(source,batch_id)) STRICT;
             CREATE TABLE IF NOT EXISTS {schema}._tq_pending_schema(
             attempt TEXT PRIMARY KEY,seconds INTEGER NOT NULL,nanos INTEGER NOT NULL) STRICT;"))?;
        // The confirmation ID includes the batch timestamp. A retry of a
        // stopped draft reuses its proposed time only for the same bytes,
        // branch schemas, contract and request. It still runs all checks.
        let attempt = fingerprint(&(
            &self.scope,
            request,
            contract,
            &draft.batch.parts,
            &draft.formats,
        ));
        if let Some((seconds, nanos)) = tx
            .query_row(
                &format!("SELECT seconds,nanos FROM {schema}._tq_pending_schema WHERE attempt=?"),
                [&attempt],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
        {
            draft.batch.published_at = seconds;
            draft.batch.published_at_nanos = nanos;
        }
        let (bound, _) =
            match pins::discover_with_draft(&tx, candidate, self, time.as_secs(), Some(&draft)) {
                Ok(result) => result,
                Err(error) => return check_error(request, error),
            };
        if !self.check_suffix(&tx, request, &bound)? {
            return Ok(PublishReply::Conflict);
        }
        if let Err(why) = candidate.accept_discovery(&bound) {
            return Ok(rejected(request, &why));
        }
        let changes = match d.schema_changes(&bound, "sqlite") {
            Ok(changes) => changes,
            Err(why) => return Ok(rejected(request, &why)),
        };
        if let Some(change) = changes.iter().find(|c| c.decision == SchemaDecision::Stop) {
            tx.execute(
                &format!(
                    "INSERT INTO {schema}._tq_pending_schema VALUES(?,?,?) ON CONFLICT DO NOTHING"
                ),
                params![
                    attempt,
                    draft.batch.published_at,
                    draft.batch.published_at_nanos
                ],
            )?;
            tx.commit()?;
            return Ok(request.rejected(Violation {
                error: change.reason.clone(),
                version: change.version,
                transition: Some(change.id.clone()),
                ..Default::default()
            }));
        }
        if let Some(change) = changes
            .iter()
            .find(|c| c.decision == SchemaDecision::Incompatible)
        {
            return Ok(rejected(request, &change.reason));
        }
        let plan = bind(bound.clone())?;
        plan.validate()?;
        if plan.definition != *d
            || plan.request.discovery.as_ref() != Some(&bound)
            || plan.schema_changes != changes
            || plan.compiler != candidate.compiler
            || !plan.action.executable()
            || plan.request.reset
            || bound.previous.as_ref().is_some_and(|p| p.definition != *d)
        {
            return Ok(PublishReply::Conflict);
        }
        // Only empty bootstrap tables, integrity placeholders and SQL temp
        // stages can be needed. No history, catalogue, head or journal writes.
        // Discard all scratch DDL before the single durable source append.
        tx.execute_batch("SAVEPOINT validate_draft")?;
        storage::prepare(
            &tx,
            d,
            bound.previous.as_ref(),
            plan.action,
            &plan.migration.copies,
        )?;
        storage::empty_checks(&tx, &plan)?;
        let staged = states::stage(&tx, d, d.history.as_ref().unwrap(), &bound, false)
            .and_then(|_| jobs::execute_jobs(&tx, &plan, &bound, self));
        if let Err(error) = staged {
            return check_error(request, error);
        }
        tx.execute_batch("ROLLBACK TO validate_draft; RELEASE validate_draft")?;
        schema_approvals::recheck(self, &bound)?;
        freeze(&tx, &self.registry, &request.source)?;
        let reply = self.append(&tx, request, &draft, contract)?;
        tx.execute(
            &format!("DELETE FROM {schema}._tq_pending_schema WHERE attempt=?"),
            [attempt],
        )?;
        tx.commit()?;
        Ok(reply)
    }
}
