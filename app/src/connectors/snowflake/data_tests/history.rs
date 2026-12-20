use super::super::{check_addresses, check_companions, registry};
use super::{Archives, Db, DbResult, HistoryInput, ReleaseSnapshot};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::{
    fingerprint, Address, HistoryRegistry, HistorySchema, SchemaProfile,
};

type Observed = BTreeMap<u64, BTreeMap<u64, String>>;
const PROFILE: SchemaProfile = SchemaProfile::Snowflake;

pub(super) fn read(
    db: &Db,
    snapshot: &ReleaseSnapshot,
    mut archives: Archives,
) -> DbResult<Vec<HistoryInput>> {
    let targets = snapshot
        .heads
        .iter()
        .map(|h| PROFILE.resolved_key(&h.definition.address, &db.database))
        .collect::<BTreeSet<_>>();
    let mut inputs = BTreeMap::new();
    let mut prefixes = registry::Prefixes::new(db);
    for head in snapshot
        .heads
        .iter()
        .filter(|h| h.definition.history.is_some())
    {
        let d = &head.definition;
        let [source] = head.positions.as_slice() else {
            return Err("data tests: expected a single history source".into());
        };
        if d.input.as_ref() != Some(&source.address)
            || source.generation != fingerprint(&source.address)
            || source.version == 0
        {
            return Err("data tests: inconsistent Snowflake source position".into());
        }
        let generations = archives
            .remove(&d.address)
            .ok_or("missing history archive")?;
        if generations.get(&source.address).map(|p| &p.0) != Some(source) {
            return Err("data tests: missing active generation".into());
        }
        for (address, (source, accepted)) in &generations {
            let mut prior = d.clone();
            prior.input = Some(address.clone());
            let prefix = prefixes.read(&prior, source)?;
            prefix.validate_prefix(&prior, source, PROFILE)?;
            let summaries = prefix.summaries(&source.address)?;
            if accepted.len() != summaries.len()
                || summaries
                    .iter()
                    .any(|b| accepted.get(&b.batch_id) != Some(b))
            {
                return Err("data tests: deliveries differ from the accepted archive".into());
            }
            let raw = prefix.formats.values().map(|f| &f.address);
            let managed = snapshot.heads.iter().map(|h| &h.definition);
            check_addresses(db, managed.clone().map(|d| &d.address).chain(raw.clone()))?;
            check_companions(&db.database, managed.clone(), raw.clone())?;
            if raw
                .clone()
                .any(|address| targets.contains(&PROFILE.resolved_key(address, &db.database)))
            {
                return Err("data tests: raw branch aliases a managed target".into());
            }
            let value = HistoryInput {
                profile: PROFILE,
                family: d.input.clone().filter(|a| a != address),
                source: source.clone(),
                observed: observe(db, &prefix, source.version)?,
                registry: prefix,
            };
            if let Some(prior) = inputs.insert(source.address.clone(), value) {
                if prior.source != *source {
                    return Err("data tests: inconsistent source boundaries".into());
                }
            }
        }
    }
    Ok(inputs.into_values().collect())
}

/// Scan each physical branch once, including all unused fields and repeated
/// deliveries. Keep an actual mismatching digest: the owner will generate
/// no_evidence for the prefix and still look for SQL counterexamples.
fn observe(db: &Db, prefix: &HistoryRegistry, through: u64) -> DbResult<Observed> {
    if db.trusted {
        // Prefixes::read already reconciled headers and immutable receipts.
        // The coverage jobs count the actual rows of each accepted part.
        return Ok(Observed::new());
    }
    let mut scans = BTreeMap::<&Address, (&HistorySchema, BTreeMap<u64, u64>)>::new();
    for batch in &prefix.batches {
        for part in &batch.parts {
            let format = prefix
                .formats
                .get(&part.schema_version)
                .ok_or("missing history schema")?;
            let (prior, parts) = scans
                .entry(&format.address)
                .or_insert_with(|| (format, BTreeMap::new()));
            if prior.layout != format.layout
                || format.version != part.version
                || parts.insert(batch.batch_id, part.version).is_some()
            {
                return Err("data tests: ambiguous physical branch".into());
            }
        }
    }
    let mut observed: Observed = prefix
        .batches
        .iter()
        .map(|b| (b.batch_id, BTreeMap::new()))
        .collect();
    for (format, mut parts) in scans.into_values() {
        for row in registry::part_counts(db, format, through)? {
            let [Some(id), Some(count), Some(digest)] = row.as_slice() else {
                return Err("data tests: malformed physical digest".into());
            };
            let id: u64 = id.parse()?;
            let version = parts
                .remove(&id)
                .ok_or("duplicate or undeclared physical part")?;
            if count.parse::<u64>()? == 0
                || digest.len() != 64
                || !digest.bytes().all(|c| c.is_ascii_hexdigit())
            {
                return Err("data tests: invalid physical digest".into());
            }
            observed
                .entry(id)
                .or_default()
                .insert(version, digest.clone());
        }
        // A successful GROUP BY omits a part with zero physical rows.
        // Derive its hash here, never from the advertised content_hash.
        for (id, version) in parts {
            use sha2::{Digest, Sha256};
            observed
                .entry(id)
                .or_default()
                .insert(version, format!("{:x}", Sha256::digest([])));
        }
    }
    Ok(observed)
}

#[cfg(test)]
mod tests {
    use super::super::inputs;
    use super::*;
    use typeql_protocol::refresh::{HistoryBatch, HistoryPart, SchemaColumn};

    #[test]
    fn shared_registry_layout_is_checked_once_per_cut_but_each_prefix_is_read() {
        use std::{cell::Cell, rc::Rc};
        let (_, receipt) = inputs::tests::publication();
        let calls = Rc::new(Cell::new((0usize, 0usize)));
        let observed = calls.clone();
        let db = Db::mock(
            receipt.scope,
            Box::new(move |sql| {
                let (layouts, headers) = observed.get();
                if !sql.starts_with("DESCRIBE TABLE ") {
                    assert!(sql.contains("BATCH_ID") && sql.contains("SOURCE="), "{sql}");
                    observed.set((layouts, headers + 1));
                    return Ok(vec![]);
                }
                observed.set((layouts + 1, headers));
                let fields = if sql.contains("BATCHES") {
                    [
                        ("BATCH_ID", "INTEGER"),
                        ("BREAKING", "BOOLEAN"),
                        ("PUBLISHED_AT", "TIMESTAMP_TZ"),
                        ("ROWS", "INTEGER"),
                        ("CONTENT_HASH", "VARCHAR"),
                    ]
                } else {
                    [
                        ("SCHEMA_VERSION", "INTEGER"),
                        ("VERSION", "INTEGER"),
                        ("INPUT_TABLE", "VARCHAR"),
                        ("LAYOUT", "VARCHAR"),
                        ("COLUMNS", "VARCHAR"),
                    ]
                };
                Ok(fields
                    .into_iter()
                    .chain([("SOURCE", "VARCHAR")])
                    .map(|(name, ty)| {
                        [name, ty, "COLUMN", "N"]
                            .map(|s| Some(s.to_owned()))
                            .to_vec()
                    })
                    .collect())
            }),
        );
        for size in [1, 6, 246] {
            calls.set((0, 0));
            let mut prefixes = registry::Prefixes::new(&db);
            for i in 0..size {
                let mut position = receipt.publication.clone();
                position.address.table = format!("METER_{i}");
                // Empty headers may never certify the requested position.
                assert!(prefixes.read(&receipt.definition, &position).is_err());
            }
            assert_eq!(calls.get(), (2, size));
        }
    }

    #[test]
    fn actual_hashes_include_empty_parts_and_exclude_the_unpublished_tail() {
        let (_, receipt) = inputs::tests::publication();
        let prefix = HistoryRegistry {
            formats: [(
                1,
                HistorySchema {
                    address: Address {
                        database: "DB.raw".into(),
                        table: "T".into(),
                    },
                    version: 1,
                    columns: [("id".into(), "id".into())].into(),
                    layout: ["_batch_id", "id", "revision", "unused"]
                        .map(|name| {
                            (
                                name.into(),
                                SchemaColumn {
                                    ty: "NUMBER(38,0)".into(),
                                    nullable: false,
                                },
                            )
                        })
                        .into(),
                },
            )]
            .into(),
            batches: [1, 2]
                .map(|id| HistoryBatch {
                    batch_id: id,

                    breaking: false,
                    published_at: id,
                    published_at_nanos: 0,
                    parts: vec![HistoryPart {
                        version: 1,
                        schema_version: 1,
                        rows: 1,
                        content_hash: Some("a".repeat(64)),
                    }],
                })
                .into(),
            ..Default::default()
        };
        let db = Db::mock(
            receipt.scope.clone(),
            Box::new(|sql| {
                assert!(
                    sql.contains(r#""DB"."raw"."T" WHERE "_batch_id" > 0 AND "_batch_id" <= 2"#)
                );
                assert!(sql.contains(r#""unused""#));
                assert!(sql.contains("PARTITION BY b"));
                Ok(vec![vec![
                    Some("1".into()),
                    Some("1".into()),
                    Some("b".repeat(64)),
                ]])
            }),
        );
        let observed = observe(&db, &prefix, 2).unwrap();
        assert_eq!(observed[&1][&1], "b".repeat(64));
        assert_eq!(
            observed[&2][&1],
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let db = Db::mock(
            receipt.scope,
            Box::new(|_| {
                Ok(vec![vec![
                    Some("3".into()),
                    Some("1".into()),
                    Some("a".repeat(64)),
                ]])
            }),
        );
        assert!(observe(&db, &prefix, 2).is_err());

        let mut trusted = Db::mock(
            db.scope.clone(),
            Box::new(|_| panic!("a trusted prefix cannot rescan rows for digest evidence")),
        );
        trusted.trusted = true;
        let mut prefix = prefix;
        prefix.trusted = true;
        for batch in &mut prefix.batches {
            batch.trust_counts();
        }
        assert!(observe(&trusted, &prefix, 2).unwrap().is_empty());
    }
}
