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
use formats::parse_layout;
pub(super) use formats::schema;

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

fn manifests(rows: &[Row], through: u64) -> Result<Vec<HistoryBatch>> {
    let batches = parse_manifests(rows, 1)?;
    if through == 0 || batches.len() as u64 != through {
        return Err("registry: incomplete published prefix".into());
    }
    Ok(batches)
}

fn parse_manifests(rows: &[Row], first: u64) -> Result<Vec<HistoryBatch>> {
    let mut batches = Vec::new();
    let mut remaining = rows;
    while let Some(header) = remaining.first() {
        let id = first
            .checked_add(batches.len() as u64)
            .filter(|id| *id != 0)
            .ok_or("registry: invalid batch number")?;
        let versions: Vec<u64> = serde_json::from_str(required(header, 7)?)?;
        if versions.is_empty()
            || versions.windows(2).any(|w| w[0] >= w[1])
            || versions.len() > remaining.len()
        {
            return Err(format!("batch {id}: incomplete or invalid parts").into());
        }
        let kind = match required(header, 4)? {
            "snapshot" => BatchKind::Snapshot,
            "delta" if id != 1 => BatchKind::Delta,
            _ => {
                return Err(format!("batch {id}: invalid kind or missing initial snapshot").into())
            }
        };
        let breaking = required(header, 5)?.parse::<bool>()?;
        let (published_at, published_at_nanos) = publication(required(header, 6)?)?;
        let mut parts = Vec::with_capacity(versions.len());
        let (group, tail) = remaining.split_at(versions.len());
        for (row, &version) in group.iter().zip(&versions) {
            let schema_version = required(row, 3)?.parse::<u64>()?;
            if required(row, 0)? != required(header, 0)?
                || required(row, 1)?.parse::<u64>()? != id
                || required(row, 2)?.parse::<u64>()? != version
                || schema_version == 0
                || required(row, 4)? != required(header, 4)?
                || required(row, 5)? != required(header, 5)?
                || required(row, 6)? != required(header, 6)?
                || serde_json::from_str::<Vec<u64>>(required(row, 7)?)? != versions
            {
                return Err(
                    format!("batch {id}: gap, duplicate or inconsistent part {version}").into(),
                );
            }
            parts.push(HistoryPart {
                version,
                schema_version,
                rows: required(row, 8)?.parse()?,
                content_hash: required(row, 9)?.into(),
            });
        }
        batches.push(HistoryBatch {
            batch_id: id,
            kind,
            breaking,
            published_at,
            published_at_nanos,
            parts,
        });
        remaining = tail;
    }
    Ok(batches)
}

fn read_batches(
    db: &Db,
    source: &str,
    after: u64,
    pinned: Option<u64>,
) -> Result<(Vec<HistoryBatch>, Option<u64>)> {
    let registry = table(&db.registry);
    let mut predicate = format!("SOURCE={}", lit(source));
    if let Some(through) = pinned {
        predicate.push_str(&format!(" AND BATCH_ID<={through}"));
    }
    // Count distinct numbers in the unselected tail without loading its
    // formats, manifests or rows. A later addition cannot invalidate a
    // pinned nonempty interval.
    let totals = db.query(&format!(
        "SELECT MIN(BATCH_ID), MAX(BATCH_ID), COUNT(DISTINCT BATCH_ID), COUNT(*)-COUNT(BATCH_ID)
         FROM {registry} WHERE {predicate}"
    ))?;
    let [total] = totals.as_slice() else {
        return Err("registry: invalid prefix count".into());
    };
    let seen = required(total, 1)?.parse::<u64>()?;
    if required(total, 0)? != "1"
        || required(total, 2)?.parse::<u64>()? != seen
        || required(total, 3)? != "0"
        || seen < after
        || pinned.is_some_and(|p| p != seen)
    {
        return Err("registry: missing or non-contiguous raw input history".into());
    }
    let through = pinned.unwrap_or_else(|| seen.min(after.saturating_add(db.max_batches)));
    let rows = manifest_rows(
        db,
        source,
        &format!("{predicate} AND BATCH_ID <= {through}"),
    )?;
    Ok((manifests(&rows, through)?, (through < seen).then_some(seen)))
}

fn manifest_rows(db: &Db, source: &str, predicate: &str) -> Result<Vec<Row>> {
    let registry = table(&db.registry);
    let rows = db.query(&format!(
        "SELECT SOURCE,BATCH_ID,VERSION,SCHEMA_VERSION,KIND,LOWER(TO_VARCHAR(BREAKING)),
                TO_VARCHAR(DATE_PART(epoch_nanosecond,PUBLISHED_AT)),PARTS,\"ROWS\",CONTENT_HASH
         FROM {registry} WHERE {predicate}
         ORDER BY BATCH_ID,VERSION"
    ))?;
    if rows
        .iter()
        .any(|r| r.first().and_then(Option::as_deref) != Some(source))
    {
        return Err("registry: ambiguous source name".into());
    }
    Ok(rows)
}

/// Data tests need the complete prefix at the release cut, never the
/// bounded next interval that a writer would consume.
pub(super) fn prefix(db: &Db, target: &Definition, position: &Position) -> Result<HistoryRegistry> {
    let schemas = formats::check_registries(db)?;
    let source = position.address.scan();
    let (batches, _) = read_batches(db, &source, 0, Some(position.version))?;
    let formats = formats::load(
        db,
        Some(&target.address),
        &schemas,
        &source,
        &position.address,
        &batches,
    )?;
    Ok(HistoryRegistry {
        batches,
        formats,
        ..Default::default()
    })
}

pub(super) fn part_counts(db: &Db, format: &HistorySchema, through: u64) -> Result<Vec<Row>> {
    let relation = format!(
        r#"{} WHERE "_batch_id" BETWEEN 1 AND {through}"#,
        table(&format.address)
    );
    db.query(&digest::digest(&relation, &format.layout, true)?)
}

pub(super) fn discover(
    db: &Db,
    plan: &RefreshPlan,
    prior: Option<&RefreshPlan>,
    time: u64,
    accepted: &BTreeMap<u64, Batch>,
) -> Result<(Interval, HistoryRegistry, Option<u64>)> {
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
    let schemas = formats::check_registries(db)?;
    let (batches, available) = read_batches(db, &source, after, pinned)?;
    let last = batches.last().ok_or("registry: missing initial snapshot")?;
    let through = last.batch_id;
    // The publication timestamp alone proves no end-to-end freshness.
    let lag = db.source_lag.and_then(|supplier| {
        time.checked_sub(last.published_at)
            .filter(|seconds| *seconds != 0 || last.published_at_nanos == 0)
            .and_then(|seconds| seconds.checked_add(supplier))
    });
    let formats = formats::load(
        db,
        Some(&plan.definition.address),
        &schemas,
        &source,
        input,
        &batches,
    )?;
    let mut registry = HistoryRegistry {
        formats,
        batches,
        ..Default::default()
    };
    digest::verify(db, &registry, through)?;
    let summaries = registry.summaries(input)?;
    for batch in &summaries {
        if let Some(saved) = accepted.get(&batch.batch_id) {
            if saved != batch {
                return Err(format!(
                    "registry: replay fingerprint mismatch at batch {}",
                    batch.batch_id
                )
                .into());
            }
        } else if batch.batch_id <= after {
            return Err("registry: accepted batch archive incomplete".into());
        }
    }

    // Only the last accepted format of EACH version and the pending
    // interval belong on the wire, even after a long chain of deltas.
    if after != 0 {
        registry.previous = prior
            .ok_or("registry: missing predecessor")?
            .history_evidence()?
            .ok_or("registry: missing predecessor evidence")?
            .latest;
    }
    if db.server_delivery {
        let earlier = registry
            .batches
            .get(..usize::try_from(after)?)
            .ok_or("registry: missing accepted delivery evidence")?;
        registry.delivery_predecessors = Some(HistoryRegistry::delivery_predecessors(earlier));
    }
    registry.batches.retain(|b| b.batch_id > after);
    let used = registry
        .previous
        .values()
        .map(|s| s.schema_version)
        .chain(
            registry
                .batches
                .iter()
                .flat_map(|b| b.parts.iter().map(|p| p.schema_version)),
        )
        .collect::<BTreeSet<_>>();
    registry.formats.retain(|id, _| used.contains(id));
    let batches = summaries
        .into_iter()
        .filter(|b| b.batch_id > after)
        .collect::<Vec<_>>();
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
    Ok((
        interval,
        registry,
        bound.map_or(available, |d| d.available_through),
    ))
}

// Only expose confirmations for compatible transitions in this exact
// interval. The same read runs again under the execution revision check.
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
            "SELECT DISTINCT ID FROM _TQ_APPROVALS WHERE ID IN ({ids})"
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
    fn part(version: &str) -> Row {
        [
            "raw.S",
            "1",
            version,
            "7",
            "snapshot",
            "false",
            "1700000000000000001",
            "[0,2]",
            "0",
            "h",
        ]
        .map(|v| Some(v.into()))
        .to_vec()
    }

    #[test]
    fn exact_publication_instant() {
        let batches = manifests(&[part("0"), part("2")], 1).unwrap();
        assert_eq!(batches[0].published_at, 1_700_000_000);
        assert_eq!(batches[0].published_at_nanos, 1);
        assert_eq!(
            publication("253402300799999999999").unwrap(),
            (253402300799, 999999999)
        );
        assert!(publication("253402300800000000000").is_err());
        assert!(publication("-1").is_err());
    }

    #[test]
    fn reject_partial_or_inconsistent_manifest() {
        assert!(manifests(&[part("0")], 1).is_err());
        assert!(manifests(&[part("0"), part("0")], 1).is_err());
        assert!(manifests(&[part("0"), part("2")], 2).is_err());
        for (i, bad) in [
            (0, "raw.s"),
            (1, "2"),
            (2, "1"),
            (3, "0"),
            (4, "delta"),
            (5, "true"),
            (6, "1700000000000000002"),
            (7, "[2,0]"),
            (8, "-1"),
        ] {
            let mut other = part("2");
            other[i] = Some(bad.into());
            assert!(manifests(&[part("0"), other], 1).is_err());
        }
    }
}
