//! The protected log binds a delivery to its original contract and formats.
//! Its continuation contains one latest format per branch and just the
//! manifests needed to prove those choices. A partial delta carries the
//! other branches forward, including branches whose last part was empty.
use super::*;
use std::collections::BTreeSet;

type Formats = BTreeMap<u64, HistorySchema>;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Frontier {
    manifests: Vec<HistoryBatch>,
    formats: BTreeMap<u64, HistorySchema>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Confirmation {
    pub(super) input: Input,
    pub(super) batch: HistoryBatch,
    pub(super) formats: BTreeMap<u64, HistorySchema>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) frontier: Option<Frontier>,
}

impl Frontier {
    fn latest(&self) -> BTreeMap<u64, (u64, u64)> {
        self.manifests
            .iter()
            .flat_map(|batch| {
                batch
                    .parts
                    .iter()
                    .map(move |part| (part.version, (batch.batch_id, part.schema_version)))
            })
            .collect()
    }

    fn validate(&self, tail: &HistoryBatch) -> Result<()> {
        let latest = self.latest();
        if self.manifests.last() != Some(tail)
            || self
                .manifests
                .windows(2)
                .any(|w| w[0].batch_id >= w[1].batch_id)
            || !latest.contains_key(&0)
            || latest.len() < 2
            || self.formats.len() != latest.len()
            || latest.iter().any(|(version, (_, schema))| {
                self.formats
                    .get(schema)
                    .is_none_or(|s| s.version != *version)
            })
            || self.manifests.iter().any(|batch| {
                batch.batch_id == 0 || !latest.values().any(|(n, _)| *n == batch.batch_id)
            })
        {
            return Err("server: incomplete protected delivery evidence".into());
        }
        Ok(())
    }

    /// The records need only be in increasing order for a legacy lookup.
    /// The publication path separately proves that the new number is next.
    pub(super) fn extend(&mut self, record: &Confirmation) -> Result<()> {
        self.add(&record.batch, &record.formats)
    }

    fn add(&mut self, batch: &HistoryBatch, formats: &Formats) -> Result<()> {
        self.manifests.push(batch.clone());
        self.manifests = HistoryRegistry::delivery_predecessors(&self.manifests);
        let latest = self.latest();
        self.formats.retain(|schema, format| {
            latest
                .get(&format.version)
                .is_some_and(|(_, id)| id == schema)
        });
        for (&schema, format) in formats {
            if self
                .formats
                .insert(schema, format.clone())
                .is_some_and(|prior| prior != *format)
            {
                return Err(PublishError::Conflict.into());
            }
        }
        Ok(())
    }

    pub(super) fn changes_format(&self, batch: &HistoryBatch) -> bool {
        batch.parts.iter().any(|part| {
            self.formats.iter().any(|(number, schema)| {
                schema.version == part.version && part.schema_version != *number
            })
        })
    }

    pub(super) fn registry(
        &self,
        db: &Db,
        req: &Request,
        record: &Confirmation,
        definition: &Definition,
    ) -> Result<HistoryRegistry> {
        let mut registry = HistoryRegistry {
            delivery_predecessors: Some(self.manifests.clone()),
            previous: self
                .formats
                .iter()
                .map(|(&number, s)| (s.version, s.reference(&record.input.address, number)))
                .collect(),
            formats: self.formats.clone(),
            batches: vec![record.batch.clone()],
            confirmations: Default::default(),
        };
        let mut changed = Vec::new();
        for (&number, schema) in &record.formats {
            match registry.formats.insert(number, schema.clone()) {
                Some(old) if &old != schema => return Err(PublishError::Conflict.into()),
                None if record.batch.batch_id > 1 => changed.push(number.to_string()),
                _ => {}
            }
        }
        // A branch can return to an earlier format that is no longer
        // latest. Its number must still denote the original layout.
        if !changed.is_empty() {
            let at = record.batch.batch_id - 1;
            let ids = changed.join(",");
            for (_, prior) in selected(
                db,
                req,
                definition,
                at,
                &format!("AND SCHEMA_VERSION IN ({ids}) GROUP BY SCHEMA_VERSION"),
            )? {
                for (id, format) in prior {
                    if record.formats.get(&id).is_some_and(|new| *new != format) {
                        return Err(PublishError::Conflict.into());
                    }
                }
            }
        }
        Ok(registry)
    }
}

impl Confirmation {
    fn verify(
        &self,
        db: &Db,
        source: &str,
        generation: &str,
        manifest: &HistoryBatch,
    ) -> Result<()> {
        if !self.input.valid(db)
            || self.input.generation != generation
            || self.input.address.scan() != source
            || self.batch != *manifest
            || self.formats.len() != manifest.parts.len()
        {
            return Err(PublishError::Conflict.into());
        }
        let registry = HistoryRegistry {
            batches: vec![manifest.clone()],
            formats: self.formats.clone(),
            ..Default::default()
        };
        validate_batches(
            manifest
                .batch_id
                .checked_sub(1)
                .ok_or("zero published batch")?,
            &registry.summaries(&self.input.address)?,
        )?;
        if let Some(frontier) = &self.frontier {
            frontier.validate(manifest)?;
            if self
                .formats
                .iter()
                .any(|(id, format)| frontier.formats.get(id) != Some(format))
            {
                return Err("server: inconsistent protected formats".into());
            }
        }
        Ok(())
    }
}

impl Frontier {
    pub(super) fn continuation(
        db: &Db,
        req: &Request,
        definition: &Definition,
        tail: &HistoryBatch,
        prior: Option<&Saved>,
    ) -> Result<Self> {
        if let Some(frontier) = prior.and_then(|s| s.record.frontier.as_ref()) {
            return Ok(frontier.clone());
        }
        // Pre-upgrade log or a direct supplier. Look up only the complete
        // manifests in which each branch last occurred, never the raw rows.
        let mut frontier = Frontier::default();
        for (batch, formats) in selected(db, req, definition, tail.batch_id, "GROUP BY VERSION")? {
            frontier.add(&batch, &formats)?;
        }
        frontier.validate(tail)?;
        if prior.is_none() {
            // Handover is allowed only after the direct supplier drained
            // the entire prefix and the archive proves these exact formats.
            let receipt = inputs::accepted_head(db, definition)?
                .ok_or("server: missing direct supplier archive")?;
            let [position] = receipt.positions.as_slice() else {
                return Err("server: ambiguous direct supplier position".into());
            };
            let latest = frontier
                .formats
                .iter()
                .map(|(&number, s)| (s.version, s.reference(&position.address, number)))
                .collect::<BTreeMap<_, _>>();
            if position.version != tail.batch_id
                || position.generation != req.generation
                || position.address.scan() != req.source
                || receipt.history.as_ref().map(|e| &e.latest) != Some(&latest)
            {
                return Err("server: direct supplier handover is incomplete".into());
            }
        }
        Ok(frontier)
    }
}

/// Keep each manifest whole, including parts already superseded by later
/// deltas. A missing, extra or mismatched confirmation must close the input.
fn selected(
    db: &Db,
    req: &Request,
    definition: &Definition,
    at: u64,
    grouping: &str,
) -> Result<Vec<(HistoryBatch, Formats)>> {
    let source = lit(req.source);
    let registry = table(&db.registry);
    let rows = db.query(&format!(
        r#"SELECT b.SOURCE,b.BATCH_ID,b.VERSION,b.SCHEMA_VERSION,b.KIND,LOWER(TO_VARCHAR(b.BREAKING)),
            TO_VARCHAR(DATE_PART(epoch_nanosecond,b.PUBLISHED_AT)),b.PARTS,b."ROWS",b.CONTENT_HASH,l.BODY
           FROM {registry} b LEFT JOIN _TQ_BATCH_LOG l ON b.SOURCE=l.SOURCE AND b.BATCH_ID=l.BATCH_ID
           WHERE b.SOURCE={source} AND b.BATCH_ID IN (
             SELECT MAX(BATCH_ID) FROM {registry} WHERE SOURCE={source} AND BATCH_ID<={at} {grouping}
           ) ORDER BY b.BATCH_ID,b.VERSION"#
    ))?;
    let mut records = Vec::new();
    let mut missing = BTreeSet::new();
    for group in rows.chunk_by(|a, b| a.get(1) == b.get(1)) {
        let first = &group[0];
        let id = first
            .get(1)
            .and_then(Option::as_deref)
            .ok_or("missing selected batch")?
            .parse::<u64>()?;
        let body = first
            .get(10)
            .ok_or("missing selected confirmation column")?
            .as_deref();
        if id == 0
            || id > at
            || group.iter().any(|row| {
                row.first().and_then(Option::as_deref) != Some(req.source)
                    || row.get(10).and_then(Option::as_deref) != body
            })
        {
            return Err("server: ambiguous selected confirmation".into());
        }
        let manifest = draft::manifest(group, id)?;
        let formats = if let Some(body) = body {
            let prior: Confirmation = serde_json::from_str(body)?;
            prior.verify(db, req.source, req.generation, &manifest)?;
            Some(prior.formats)
        } else {
            missing.insert(id);
            None
        };
        records.push((manifest, formats));
    }
    let mut archive = if let Some(last) = missing.last() {
        // Only a prefix before the first server publication may lack
        // server receipts. A hole inside the protected log is corruption.
        let seen = db.query(&format!(
            "SELECT 1 FROM _TQ_BATCH_LOG WHERE SOURCE={source} AND BATCH_ID<={last} LIMIT 1"
        ))?;
        if !seen.is_empty() {
            return Err("server: missing server publication record".into());
        }
        inputs::archived_delivery(db, definition, &missing)?
    } else {
        BTreeMap::new()
    };
    records
        .into_iter()
        .map(|(manifest, formats)| {
            let formats = match formats {
                Some(formats) => formats,
                None => {
                    let (accepted, formats) = archive
                        .remove(&manifest.batch_id)
                        .ok_or("server: unconfirmed supplier batch")?;
                    if accepted != manifest {
                        return Err(
                            "server: direct supplier batch differs from the accepted archive"
                                .into(),
                        );
                    }
                    formats
                }
            };
            Ok((manifest, formats))
        })
        .collect()
}

pub(super) struct Saved {
    pub(super) record: Confirmation,
    pub(super) body: String,
}

pub(super) fn saved(db: &Db, req: &Request, manifest: &HistoryBatch) -> Result<Option<Saved>> {
    let rows = db.query(&format!(
        "SELECT BODY FROM _TQ_BATCH_LOG WHERE SOURCE={} AND BATCH_ID={} LIMIT 2",
        lit(req.source),
        manifest.batch_id
    ))?;
    if rows.is_empty() {
        return Ok(None);
    }
    let [row] = rows.as_slice() else {
        return Err(PublishError::Conflict.into());
    };
    let body = row
        .first()
        .and_then(Option::as_deref)
        .ok_or("missing saved confirmation")?;
    let record: Confirmation = serde_json::from_str(body)?;
    record.verify(db, req.source, req.generation, manifest)?;
    Ok(Some(Saved {
        record,
        body: body.to_owned(),
    }))
}

pub(in super::super) fn previous_format(
    db: &Db,
    input: &Address,
    id: u64,
    version: u64,
    schema: u64,
    body: &str,
) -> Result<HistorySchema> {
    let mut record: Confirmation = serde_json::from_str(body)?;
    record.verify(db, &input.scan(), &fingerprint(input), &record.batch)?;
    if record.input.address != *input
        || record.batch.batch_id != id
        || !record
            .batch
            .parts
            .iter()
            .any(|part| part.version == version && part.schema_version == schema)
    {
        return Err("server: unauthenticated pending format".into());
    }
    record
        .formats
        .remove(&schema)
        .filter(|format| format.version == version)
        .ok_or_else(|| "server: missing pending format".into())
}
