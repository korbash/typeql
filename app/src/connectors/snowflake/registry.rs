//! Attest the supplier's immutable raw prefix. All the reads here are
//! covered by the caller's coordination revision, including re-discovery
//! before publication. No session state survives a protocol request.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

mod digest;
pub(super) mod draft;
mod formats;
pub use digest::fixture_hash_sql;
pub(super) use digest::{digest_sql, table_fingerprint};
pub(super) use formats::parse_layout;
pub(super) use formats::{schema, unique, REGISTRIES};

type Layout = BTreeMap<String, SchemaColumn>;
type Row = Vec<Option<String>>;

fn required(row: &[Option<String>], index: usize) -> Result<&str> {
    row.get(index)
        .and_then(Option::as_deref)
        .ok_or_else(|| format!("registry: missing or NULL field {index}").into())
}

// The API carries exact epoch nanoseconds as decimal text. In particular,
// never route the fractional second through a JSON or Rust floating point.
fn publication(text: &str) -> Result<(u64, u32)> {
    let n: u128 = text.parse()?;
    if n >= 253_402_300_800_000_000_000 {
        return Err("registry: published_at out of range".into());
    }
    Ok(((n / 1_000_000_000) as u64, (n % 1_000_000_000) as u32))
}

fn batch(row: &Row, mut parts: Vec<HistoryPart>, trusted: bool) -> Result<HistoryBatch> {
    let (published_at, published_at_nanos) = publication(required(row, 3)?)?;
    parts.sort_unstable_by_key(|part| part.version);
    let b = HistoryBatch {
        batch_id: required(row, 1)?.parse()?,
        breaking: required(row, 2)?.parse()?,
        published_at,
        published_at_nanos,
        parts,
    };
    // Only the parsed batch number and fixed labels may reach the caller.
    let rows = b
        .parts
        .iter()
        .try_fold(0_u64, |n, part| n.checked_add(part.rows));
    if rows != Some(required(row, 4)?.parse::<u64>()?) {
        return Err(format!("check: batch {} rows mismatch", b.batch_id).into());
    }
    if !trusted && b.content_hash()? != required(row, 5)? {
        return Err(format!("check: batch {} content_hash mismatch", b.batch_id).into());
    }
    Ok(b)
}

fn read_batches(
    db: &Db,
    headers: &Address,
    input: &Address,
    target: &Definition,
    after: u64,
    pinned: Option<u64>,
) -> Result<HistoryRegistry> {
    let name = input.scan();
    let source = name.as_str();
    let mut predicate = format!("SOURCE={}", lit(source));
    if let Some(through) = pinned {
        predicate.push_str(&format!(" AND BATCH_ID<={through}"));
    }
    let rows = header_rows(
        db,
        headers,
        source,
        &format!("{predicate} AND BATCH_ID>{after}"),
    )?;
    let through = after
        .checked_add(rows.len().try_into()?)
        .ok_or("batch overflow")?;
    if through == 0 || pinned.is_some_and(|p| p != through) {
        return Err("registry: missing or non-contiguous batch".into());
    }
    let mut formats = formats::load_selected(
        db,
        Some(&target.address),
        &formats::schemas(db),
        source,
        input,
        &BTreeSet::new(),
    )?;
    let history = target
        .history
        .as_ref()
        .ok_or("registry: missing history definition")?;
    for schema in formats.values() {
        schema.validate_key_columns(history)?;
    }
    let mut parts = BTreeMap::<u64, Vec<HistoryPart>>::new();
    if db.trusted {
        // A GROUP BY cannot reconstruct an explicitly declared empty part.
        // The original confirmation records every declared branch. Read
        // no rows from a carrier until its header has been confirmed.
        let records = db.query(&format!("SELECT BATCH_ID,BODY FROM _TQ_BATCH_LOG WHERE SOURCE={} AND BATCH_ID>{after} AND BATCH_ID<={through} ORDER BY BATCH_ID",lit(source)))?;
        for row in records {
            let id = required(&row, 0)?.parse::<u64>()?;
            let saved = publish::Confirmation::read(db, required(&row, 1)?)?;
            saved.verify(db, source, &fingerprint(input), &saved.batch)?;
            if id != saved.batch.batch_id
                || id <= after
                || id > through
                || batch(
                    &rows[(id - after - 1) as usize],
                    saved.batch.parts.clone(),
                    db.trusted,
                )? != saved.batch
                || saved
                    .formats
                    .iter()
                    .any(|(key, value)| formats.get(key) != Some(value))
                || parts.insert(id, saved.batch.parts).is_some()
            {
                return Err("registry: inconsistent accepted delivery".into());
            }
        }
        if parts.len() != rows.len() {
            return Err("registry: incomplete accepted input archive".into());
        }
    } else {
        for (&number, format) in &formats {
            for row in counts(db, format, after, through)? {
                parts
                    .entry(required(&row, 0)?.parse()?)
                    .or_default()
                    .push(HistoryPart {
                        version: format.version,
                        schema_version: number,
                        rows: required(&row, 1)?.parse()?,
                        content_hash: Some(required(&row, 2)?.into()),
                    });
            }
        }
    }
    let mut batches = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let id = after + i as u64 + 1;
        let item = batch(row, parts.remove(&id).unwrap_or_default(), db.trusted)?;
        if item.batch_id != id {
            return Err("registry: missing or repeated batch".into());
        }
        batches.push(item);
    }
    if batches.len() as u64 != through - after || !parts.is_empty() {
        return Err("registry: incomplete published prefix".into());
    }
    let used = batches
        .iter()
        .flat_map(|b| b.parts.iter().map(|p| p.schema_version))
        .collect::<BTreeSet<_>>();
    formats.retain(|number, _| used.contains(number));
    Ok(HistoryRegistry {
        trusted: db.trusted,
        formats,
        batches,
        ..Default::default()
    })
}

fn manifest_rows(db: &Db, source: &str, predicate: &str) -> Result<Vec<Row>> {
    header_rows(db, &db.registry, source, predicate)
}

fn header_rows(db: &Db, headers: &Address, source: &str, predicate: &str) -> Result<Vec<Row>> {
    let registry = table(headers);
    let digest = if db.trusted { "" } else { ",CONTENT_HASH" };
    let rows = db.query(&format!(
        "SELECT SOURCE,BATCH_ID,LOWER(TO_VARCHAR(BREAKING)),
                TO_VARCHAR(DATE_PART(epoch_nanosecond,PUBLISHED_AT)),\"ROWS\"{digest}
         FROM {registry} WHERE {predicate}
         ORDER BY BATCH_ID"
    ))?;
    if rows
        .iter()
        .any(|r| r.first().and_then(Option::as_deref) != Some(source))
    {
        return Err("registry: ambiguous source name".into());
    }
    Ok(rows)
}

/// One registry pair is shared by every family in a pinned verification.
/// Only the shared layout is reusable. Every source still needs its own
/// headers, branch layouts, exact prefix and evidence for the selected mode.
pub(super) struct Prefixes<'a> {
    db: &'a Db,
    checked: bool,
}

impl<'a> Prefixes<'a> {
    pub(super) fn new(db: &'a Db) -> Self {
        Self { db, checked: false }
    }

    pub(super) fn read(
        &mut self,
        target: &Definition,
        position: &Position,
    ) -> Result<HistoryRegistry> {
        if !self.checked {
            formats::check_registries(self.db)?;
            self.checked = true;
        }
        read_batches(
            self.db,
            &self.db.registry,
            &position.address,
            target,
            0,
            Some(position.version),
        )
    }
}

pub(super) fn part_counts(db: &Db, format: &HistorySchema, through: u64) -> Result<Vec<Row>> {
    counts(db, format, 0, through)
}
fn counts(db: &Db, format: &HistorySchema, after: u64, through: u64) -> Result<Vec<Row>> {
    let relation = format!(
        r#"{} WHERE "_batch_id" > {after} AND "_batch_id" <= {through}"#,
        table(&format.address)
    );
    db.query(&digest::digest(&relation, &format.layout, true)?)
}

pub(super) fn drafts(db: &Db) -> Address {
    Address {
        database: db.registry.database.clone(),
        table: "_TQ_DRAFTS".into(),
    }
}

pub(super) fn discover(
    db: &Db,
    plan: &RefreshPlan,
    prior: Option<&RefreshPlan>,
    time: u64,
) -> Result<(Interval, HistoryRegistry)> {
    let input = plan
        .definition
        .input
        .as_ref()
        .ok_or("missing Snowflake input")?;
    let source = format!("{}.{}", input.database, input.table);
    let raw = |state: &Discovery| {
        state
            .intervals
            .iter()
            .find(|i| i.to.address == *input)
            .cloned()
    };
    let generation = fingerprint(input);
    let predecessor = prior
        .and_then(|p| p.request.discovery.as_ref())
        .and_then(raw);
    let from = predecessor.map(|i| i.to);
    if from.as_ref().is_some_and(|p| p.generation != generation) {
        return Err("registry: different source generation".into());
    }
    let after = from.as_ref().map_or(0, |p| p.version);
    let bound = plan.request.discovery.as_ref();
    let pinned = bound
        .and_then(raw)
        .filter(|i| !i.batches.is_empty())
        .map(|i| i.to.version);
    formats::check_registries(db)?;
    let head = db.query(&format!(
        "SELECT COALESCE(MAX(BATCH_ID),0) FROM {} WHERE SOURCE={}",
        table(&db.registry),
        lit(&source)
    ))?;
    let high = match head.as_slice() {
        [row] if row.len() == 1 => required(row, 0)?.parse::<u64>()?,
        _ => return Err("registry: missing source high water mark".into()),
    };
    if high < after
        || !db.trusted && high != after
        || db.trusted && pinned.is_some_and(|p| p != high)
    {
        return Err("registry: BATCHES does not match the accepted position".into());
    }
    let headers = if db.trusted {
        db.registry.clone()
    } else {
        drafts(db)
    };
    let mut registry = read_batches(
        db,
        &headers,
        input,
        &plan.definition,
        after,
        if db.trusted { Some(high) } else { pinned },
    )?;
    let through = after + registry.batches.len() as u64;
    let stamp = if let Some(batch) = registry.batches.last() {
        (batch.published_at, batch.published_at_nanos)
    } else {
        let rows = manifest_rows(
            db,
            &source,
            &format!("SOURCE={} AND BATCH_ID={after}", lit(&source)),
        )?;
        let [row] = rows.as_slice() else {
            return Err("registry: missing accepted delivery".into());
        };
        publication(required(row, 3)?)?
    };
    // The publication timestamp alone proves no end-to-end freshness.
    let lag = db.source_lag.and_then(|supplier| {
        time.checked_sub(stamp.0)
            .filter(|seconds| *seconds != 0 || stamp.1 == 0)
            .and_then(|seconds| seconds.checked_add(supplier))
    });
    let summaries = registry.summaries(input)?;
    if after != 0 {
        registry.previous = prior
            .ok_or("registry: missing predecessor")?
            .history_evidence()?
            .ok_or("registry: missing predecessor evidence")?
            .latest;
    }
    registry
        .formats
        .extend(draft::previous(db, input, &registry.previous)?);
    let batches = summaries;
    let interval = Interval {
        from,
        to: Position {
            address: input.clone(),
            generation,
            version: through,
        },
        ancestors: vec![],
        definition: None,
        publications: vec![],
        history: true,
        breaking: batches.iter().any(|b| b.breaking),
        lag,
        volume: None,
        batches,
    };
    Ok((interval, registry))
}

pub(super) fn bind_approvals(db: &Db, plan: &RefreshPlan, state: &mut Discovery) -> Result<()> {
    if state.history.is_none() || plan.definition.on_schema_change != SchemaPolicy::Stop {
        return Ok(());
    }
    let pending = plan
        .definition
        .schema_changes(state, &plan.request.dialect)?
        .into_iter()
        .filter(|c| c.decision == SchemaDecision::Stop)
        .map(|c| c.id)
        .collect::<BTreeSet<_>>();
    if !pending.is_empty() {
        let ids = pending
            .iter()
            .map(|id| lit(id))
            .collect::<Vec<_>>()
            .join(",");
        let registry = state.history.as_mut().ok_or("missing batch history")?;
        for row in db.query(&format!(
            "SELECT ID FROM _TQ_APPROVALS WHERE ID IN ({ids}) GROUP BY ID"
        ))? {
            let id = required(&row, 0)?;
            if pending.contains(id) {
                registry.confirmations.insert(id.into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_publication_instant() {
        let row = [
            "raw.S",
            "1",
            "false",
            "1700000000000000001",
            "0",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ]
        .map(|v| Some(v.into()))
        .to_vec();
        let batches = [batch(&row, vec![], false).unwrap()];
        assert_eq!(batches[0].published_at, 1_700_000_000);
        assert_eq!(batches[0].published_at_nanos, 1);
        assert_eq!(
            publication("253402300799999999999").unwrap(),
            (253402300799, 999999999)
        );
        assert!(publication("253402300800000000000").is_err());
        assert!(publication("-1").is_err());
    }
}
