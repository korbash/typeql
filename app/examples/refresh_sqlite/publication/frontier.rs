//! The publication boundary is independent of every consumer cursor. Only
//! pointers into immutable source rows are indexed here. A later repeat must
//! never move a pair to another delivery, even before its first refresh.
use super::*;

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(in super::super) struct Frontier {
    pub(super) formats: BTreeMap<u64, HistorySchema>,
    latest: BTreeMap<u64, HistoryBatch>,
    #[serde(default)]
    generation: Option<String>,
    // Formats can be superseded, then used again. The last manifest of
    // a logical branch alone cannot tell which physical formats remain.
    #[serde(default)]
    last: BTreeMap<u64, u64>,
}

impl Frontier {
    fn advance(&mut self, batch: &HistoryBatch) {
        for part in &batch.parts {
            self.latest.insert(part.version, batch.clone());
            self.last.insert(part.schema_version, batch.batch_id);
        }
    }

    pub(super) fn tail(&self, after: u64) -> impl Iterator<Item = (u64, &HistorySchema, u64)> {
        self.formats.iter().filter_map(move |(&id, schema)| {
            let last = self.last[&id];
            (last > after).then_some((id, schema, last))
        })
    }

    pub(in super::super) fn check_tail(&self, d: &Definition, after: u64) -> Result<()> {
        for (_, format, _) in self.tail(after) {
            d.validate_history_schema(format, SchemaProfile::Sqlite)
                .map_err(|why| format!("pending: incompatible unprocessed format: {why}"))?;
        }
        Ok(())
    }

    fn tip(&self) -> Option<&HistoryBatch> {
        self.latest.values().max_by_key(|b| b.batch_id)
    }

    pub(in super::super) fn load(
        tx: &Transaction,
        settings: &Settings,
        request: &PublishRequest,
        d: &Definition,
        accepted: u64,
        installation: &str,
    ) -> Result<Self> {
        let schema = quote(&settings.registry.database);
        let source = &request.source;
        let before = request.batch_id - 1;
        let database = &settings.registry.database;
        if storage::exists(tx, database, "_tq_frontier")?
            && (!storage::exists(tx, database, "_tq_pairs")?
                || !storage::exists(tx, database, "_tq_latest")?)
        {
            return Err("unavailable publication index".into());
        }
        tx.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS {schema}._tq_frontier(
                source TEXT PRIMARY KEY, owner TEXT NOT NULL, state TEXT NOT NULL) STRICT;
             CREATE TABLE IF NOT EXISTS {schema}._tq_pairs(
                source TEXT NOT NULL, id ANY NOT NULL, revision ANY NOT NULL,
                schema_version INTEGER NOT NULL, batch_id INTEGER NOT NULL, digest BLOB NOT NULL,
                PRIMARY KEY(source,id,revision)) STRICT, WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS {schema}._tq_latest(
                source TEXT NOT NULL, id ANY NOT NULL, revision ANY NOT NULL,
                PRIMARY KEY(source,id)) STRICT, WITHOUT ROWID;"
        ))?;
        if accepted > before {
            return Err("stale: invalid publication cursor".into());
        }
        if let Some(frontier) = Self::verified(
            tx,
            settings,
            source,
            Some(&request.generation),
            before,
            installation,
        )? {
            return Ok(frontier);
        }
        if before == 0 {
            return Ok(Self::default());
        }
        Self::handover(tx, settings, request, d, accepted)
    }

    pub(super) fn verified(
        tx: &Transaction,
        settings: &Settings,
        source: &str,
        expected: Option<&str>,
        before: u64,
        installation: &str,
    ) -> Result<Option<Self>> {
        let schema = quote(&settings.registry.database);
        // The source's protected receipt and frontier bind the generation.
        let saved: Option<(String, String)> = tx
            .query_row(
                &format!("SELECT owner,state FROM {schema}._tq_frontier WHERE source=?"),
                [source],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((scope, body)) = saved else {
            return Ok(None);
        };
        let mut frontier: Self = serde_json::from_str(&body)?;
        if frontier.last.is_empty() {
            // Existing installations without per-format bounds must treat
            // every historical format as pending until their cursor catches up.
            frontier.last = frontier.formats.keys().map(|&id| (id, before)).collect();
        }
        if !frontier.last.keys().eq(frontier.formats.keys())
            || frontier.last.values().any(|&v| v == 0 || v > before)
            || frontier.latest.values().any(|batch| {
                batch.parts.iter().any(|p| {
                    frontier
                        .last
                        .get(&p.schema_version)
                        .is_none_or(|&n| n < batch.batch_id)
                })
            })
        {
            return Err("stale: invalid format boundary".into());
        }
        let tip = frontier.tip().ok_or("missing predecessor")?;
        // Legacy server frontiers were restricted to the initial generation.
        let generation = frontier.generation.as_deref().unwrap_or("initial");
        if expected.is_some_and(|id| id != generation) {
            return Err("stale: invalid source generation".into());
        }
        let owner = fingerprint(&(installation, &settings.scope, generation));
        if scope != owner
            || tip.batch_id != before
            || !settings.matches(tx, source, tip)?
            || !settings.has_receipt(tx, source, generation, tip, &frontier.formats)?
            || discovery::states::load(
                tx,
                &settings.registry,
                source,
                frontier.formats.keys().copied().collect(),
            )? != frontier.formats
        {
            return Err("stale: invalid published predecessor".into());
        }
        Ok(Some(frontier))
    }

    // Only the first server publication over an older installation reaches
    // this path. Compare the consumed prefix with the verified catalogue
    // and each outstanding number with its original server receipt.
    fn handover(
        tx: &Transaction,
        settings: &Settings,
        request: &PublishRequest,
        d: &Definition,
        accepted: u64,
    ) -> Result<Self> {
        let through = request.batch_id - 1;
        let registry = &settings.registry;
        let source = &request.source;
        storage::checked_head(tx, &d.address, &settings.scope)?;
        let prefix = discovery::states::discover(
            tx,
            registry,
            d,
            discovery::Window {
                after: accepted,
                through,
                recheck: true,
            },
        )?;
        let mut frontier = Self::default();
        for batch in &prefix.accepted {
            frontier.advance(batch);
        }
        for batch in &prefix.registry.batches {
            if !settings.has_receipt(
                tx,
                source,
                &request.generation,
                batch,
                &prefix.registry.formats,
            )? {
                return Err("stale: drain direct deliveries before handover".into());
            }
            frontier.advance(batch);
        }
        if frontier.tip().map(|b| b.batch_id) != Some(through) {
            return Err("stale: missing handover predecessor".into());
        }
        frontier.formats = discovery::states::load(
            tx,
            registry,
            source,
            discovery::selected_versions(tx, registry, source, through)?,
        )?;
        for (&version, format) in &frontier.formats {
            // Discovery summarizes the consumed prefix by final branch.
            // Every omitted historical format was already materialized.
            frontier.last.entry(version).or_insert(accepted);
            index_part(tx, registry, source, version, format, None)?;
        }
        Ok(frontier)
    }

    pub(super) fn registry(&self, source: &Address, draft: &Draft) -> Result<HistoryRegistry> {
        let mut registry = HistoryRegistry {
            batches: vec![draft.batch.clone()],
            delivery_predecessors: Some(discovery::states::predecessors(&self.latest)),
            ..HistoryRegistry::default()
        };
        for (&version, batch) in &self.latest {
            let part = batch
                .parts
                .iter()
                .find(|p| p.version == version)
                .ok_or("missing predecessor branch")?;
            let id = part.schema_version;
            let schema = self.formats.get(&id).ok_or("missing predecessor format")?;
            registry
                .previous
                .insert(version, schema.reference(source, id));
            registry.formats.insert(id, schema.clone());
        }
        registry.formats.extend(draft.formats.clone());
        Ok(registry)
    }

    pub(super) fn commit(
        mut self,
        tx: &Transaction,
        settings: &Settings,
        request: &PublishRequest,
        draft: &Draft,
        installation: &str,
    ) -> Result<()> {
        for (&version, format) in &draft.formats {
            index_part(
                tx,
                &settings.registry,
                &request.source,
                version,
                format,
                Some(request.batch_id),
            )?;
        }
        self.formats.extend(draft.formats.clone());
        self.advance(&draft.batch);
        self.generation = Some(request.generation.clone());
        tx.execute(
            &format!(
                "INSERT INTO {}._tq_frontier VALUES(?,?,?)
                ON CONFLICT(source) DO UPDATE SET state=excluded.state",
                quote(&settings.registry.database)
            ),
            params![
                request.source,
                fingerprint(&(installation, &settings.scope, &request.generation)),
                serde_json::to_string(&self)?
            ],
        )?;
        Ok(())
    }
}

fn index_part(
    tx: &Transaction,
    registry: &Address,
    source: &str,
    version: u64,
    format: &HistorySchema,
    batch: Option<u64>,
) -> Result<()> {
    let schema = quote(&registry.database);
    let relation = table(&format.address);
    let filter = if batch.is_some() {
        "r._batch_id=?3".to_owned()
    } else {
        format!(
            "r._batch_id IN (SELECT batch_id FROM {} WHERE source=?1 AND schema_version=?2)",
            table(registry)
        )
    };
    let digest = discovery::states::row_digest(format);
    // A format can package many batches at handover. Retain the first
    // occurrence across formats independently of iteration order.
    let pairs = format!(
        "INSERT INTO {schema}._tq_pairs
        SELECT ?1,r.id COLLATE BINARY,r.revision COLLATE BINARY,?2,r._batch_id,min({digest})
        FROM {relation} r WHERE {filter}
        GROUP BY r._batch_id,r.id COLLATE BINARY,r.revision COLLATE BINARY
        ON CONFLICT(source,id,revision) DO UPDATE SET
          batch_id=excluded.batch_id,schema_version=excluded.schema_version,digest=excluded.digest
          WHERE excluded.batch_id < batch_id"
    );
    let latest = format!(
        "INSERT INTO {schema}._tq_latest
        SELECT ?1,r.id COLLATE BINARY,max(r.revision COLLATE BINARY)
        FROM {relation} r WHERE {filter} GROUP BY r.id COLLATE BINARY
        ON CONFLICT(source,id) DO UPDATE SET revision=excluded.revision
          WHERE excluded.revision > revision"
    );
    for sql in [pairs, latest] {
        if let Some(id) = batch {
            tx.execute(&sql, params![source, version, id])?;
        } else {
            tx.execute(&sql, params![source, version])?;
        }
    }
    Ok(())
}
