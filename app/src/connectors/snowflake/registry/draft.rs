//! A private delivery. A reader of BATCHES never sees these rows until the
//! final transaction commits.
use super::*;

/// Only inspect the requested manifest. The registry's continuity is
/// established by the append transaction, independently of refresh cuts.
pub(in super::super) fn get(
    db: &Db,
    source: &str,
    number: u64,
) -> Result<Option<publish::Confirmation>> {
    let predicate = format!("SOURCE={}", lit(source));
    let rows = manifest_rows(db, source, &format!("{predicate} AND BATCH_ID={number}"))?;
    let Some(header) = rows.first() else {
        return Ok(None);
    };
    if rows.len() != 1 {
        return Err("registry: ambiguous batch number".into());
    }
    let id = required(header, 1)?.parse::<u64>()?;
    let records = db.query(&format!(
        "SELECT BODY FROM _TQ_BATCH_LOG WHERE SOURCE={} AND BATCH_ID={id} LIMIT 2",
        lit(source)
    ))?;
    let [record] = records.as_slice() else {
        return Err(publish::PublishError::Conflict.into());
    };
    let confirmation = publish::Confirmation::read(db, required(record, 0)?)?;
    if batch(header, confirmation.batch.parts.clone(), db.trusted)? != confirmation.batch {
        return Err(publish::PublishError::Conflict.into());
    }
    Ok(Some(confirmation))
}

/// Resolve only the most recent accepted mapping per branch.
pub(in super::super) fn previous(
    db: &Db,
    input: &Address,
    latest: &BTreeMap<u64, SchemaRef>,
) -> Result<BTreeMap<u64, HistorySchema>> {
    if latest.is_empty() {
        return Ok(BTreeMap::new());
    }
    let selected = latest.values().map(|s| s.schema_version).collect();
    formats::load_selected(
        db,
        None,
        &formats::schemas(db),
        &input.scan(),
        input,
        &selected,
    )
}

fn unselected(db: &Db, source: &str, selected: &BTreeSet<&str>) -> Result<Vec<Address>> {
    let (namespace, _) = source.rsplit_once('.').ok_or("missing input namespace")?;
    let schemas = formats::schemas(db);
    let mut others = Vec::new();
    for row in db.query(&format!(
        "SELECT INPUT_TABLE FROM {} WHERE SOURCE={}",
        table(&schemas),
        lit(source)
    ))? {
        let name = required(&row, 0)?;
        if !selected.contains(name) {
            if name.contains('.') {
                return Err("registry: invalid draft table name".into());
            }
            others.push(Address {
                database: namespace.to_owned(),
                table: name.into(),
            });
        }
    }
    check_addresses(db, &others)?;
    Ok(others)
}

/// One round trip for counts, raw digests and omitted carriers in the usual
/// case. Keep wide inputs in separate requests, never split a single digest.
fn probe(db: &Db, probes: &[String]) -> Result<Vec<(u64, Option<String>)>> {
    const LIMIT: usize = 256 * 1024;
    const UNION: &str = " UNION ALL ";
    let mut measurements = Vec::with_capacity(probes.len());
    while measurements.len() < probes.len() {
        let start = measurements.len();
        let mut sql = probes[start].clone();
        let mut end = start + 1;
        while end < probes.len() && sql.len() + UNION.len() + probes[end].len() <= LIMIT {
            sql.push_str(UNION);
            sql.push_str(&probes[end]);
            end += 1;
        }
        sql.push_str(" ORDER BY PART_INDEX");
        for row in db.query(&sql)? {
            if required(&row, 0)?.parse::<usize>()? != measurements.len() {
                return Err("registry: unexpected draft part index".into());
            }
            let hash = if db.trusted {
                None
            } else {
                Some(required(&row, 2)?.into())
            };
            measurements.push((required(&row, 1)?.parse()?, hash));
        }
        if measurements.len() != end {
            return Err("registry: incomplete draft measurement".into());
        }
    }
    Ok(measurements)
}

/// Read the same formats for the original publication and all retries. Never
/// trust a digest from the caller or skip a physical table for an empty part.
/// None denotes a proven part mismatch. Errors leave the outcome unknown.
pub(in super::super) fn measure(
    db: &Db,
    input: &Address,
    batch: &mut HistoryBatch,
) -> Result<Option<(BTreeMap<u64, HistorySchema>, Vec<Address>)>> {
    let schemas = formats::check_registries(db)?;
    let source = input.scan();
    let formats = formats::load(
        db,
        None,
        &schemas,
        &source,
        input,
        std::slice::from_ref(batch),
    )?;
    check_addresses(db, formats.values().map(|s| &s.address))?;
    let id = batch.batch_id;
    let mut selected = BTreeSet::new();
    let mut probes = Vec::new();
    for part in &batch.parts {
        let schema = formats
            .get(&part.schema_version)
            .ok_or("missing draft format")?;
        if schema.version != part.version || !selected.insert(schema.address.table.as_str()) {
            return Ok(None);
        }
        let relation = format!(r#"{} WHERE "_batch_id"={id}"#, table(&schema.address));
        let index = probes.len();
        probes.push(if db.trusted {
            format!("SELECT {index} AS PART_INDEX, COUNT(*) AS N FROM {relation}")
        } else {
            let digest = digest_sql(&relation, &schema.layout)?;
            format!("SELECT {index} AS PART_INDEX, N, DIGEST FROM ({digest})")
        });
    }

    // A delta can name a subset of branches. Rows in *other* registered
    // carriers for this batch are an undeclared part, even for a newly
    // registered table which has never appeared in a published manifest.
    let others = unselected(db, &source, &selected)?;
    let extra = if db.trusted { "" } else { ", ''" };
    for address in &others {
        probes.push(format!(
            r#"SELECT {} AS PART_INDEX, COUNT(*){extra} FROM (SELECT 1 FROM {} WHERE "_batch_id"={id} LIMIT 1)"#,
            probes.len(),table(address)
        ));
    }
    let measured = probe(db, &probes)?;
    if measured[batch.parts.len()..]
        .iter()
        .any(|(rows, _)| *rows != 0)
    {
        return Ok(None);
    }
    for (part, (rows, digest)) in batch.parts.iter_mut().zip(measured) {
        part.rows = rows;
        part.content_hash = digest;
    }
    Ok(Some((formats, others)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probes_share_a_round_trip_and_check_every_index_even_across_chunks() {
        let (_, receipt) = inputs::tests::publication();
        let db = Db::mock(
            receipt.scope,
            Box::new(|sql| {
                let result =
                    |i: &str| vec![Some(i.to_string()), Some("0".into()), Some("digest".into())];
                assert!(sql.ends_with(" ORDER BY PART_INDEX"));
                if sql.starts_with("part0") {
                    assert!(sql.contains("part0 UNION ALL part1"));
                    return Ok(vec![result("0"), result("1")]);
                }
                if sql.starts_with("wide") {
                    return Ok(vec![result("2")]);
                }
                Ok(vec![result("1")])
            }),
        );
        let records = probe(
            &db,
            &[
                "part0".into(),
                "part1".into(),
                format!("wide{}", "x".repeat(256 * 1024)),
            ],
        )
        .unwrap();
        assert_eq!(records.len(), 3);
        assert!(probe(&db, &["wrong".into()]).is_err());
    }
}
