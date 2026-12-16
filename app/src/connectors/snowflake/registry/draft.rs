//! A private delivery. A reader of BATCHES never sees these rows until the
//! final transaction commits. These functions run under one optimistic REV.
use super::*;

/// Only inspect the requested manifest. The registry's continuity is
/// established by the append transaction, independently of refresh cuts.
fn lookup(db: &Db, source: &str, requested: Option<u64>) -> Result<Option<HistoryBatch>> {
    let predicate = format!("SOURCE={}", lit(source));
    let number = requested.map_or_else(
        || {
            format!(
                "(SELECT MAX(BATCH_ID) FROM {} WHERE {predicate})",
                table(&db.registry)
            )
        },
        |id| id.to_string(),
    );
    let rows = manifest_rows(db, source, &format!("{predicate} AND BATCH_ID={number}"))?;
    let Some(header) = rows.first() else {
        return Ok(None);
    };
    let first = requested.unwrap_or(required(header, 1)?.parse()?);
    Ok(Some(manifest(&rows, first)?))
}

pub(in super::super) fn manifest(rows: &[Row], id: u64) -> Result<HistoryBatch> {
    let mut batches = parse_manifests(rows, id)?;
    if batches.len() != 1 {
        return Err("registry: ambiguous batch number".into());
    }
    Ok(batches.remove(0))
}

pub(in super::super) fn get(db: &Db, source: &str, id: u64) -> Result<Option<HistoryBatch>> {
    lookup(db, source, Some(id))
}

pub(in super::super) fn tail(db: &Db, source: &str) -> Result<Option<HistoryBatch>> {
    lookup(db, source, None)
}

/// One witness per *format*, independently of the number of published
/// deliveries waiting for refresh. The protected log fixes the meaning of
/// SCHEMAS even if the latest delivery used another representation.
pub(in super::super) fn pending_formats(
    db: &Db,
    definition: &Definition,
    accepted: u64,
    id: u64,
    measured: &BTreeMap<u64, HistorySchema>,
) -> Result<BTreeMap<u64, HistorySchema>> {
    if accepted >= id {
        return Err("registry: draft precedes the accepted history".into());
    }
    if accepted + 1 == id {
        return Ok(BTreeMap::new());
    }
    let input = definition.input.as_ref().ok_or("missing history input")?;
    let source = input.scan();
    let rows = db.query(&format!(
        "WITH pending AS (
           SELECT VERSION, SCHEMA_VERSION, MAX(BATCH_ID) AS LAST_ID
           FROM {} WHERE SOURCE={source} AND BATCH_ID>{accepted} AND BATCH_ID<{id}
           GROUP BY VERSION, SCHEMA_VERSION
         )
         SELECT p.VERSION, p.SCHEMA_VERSION, p.LAST_ID, l.BODY
         FROM pending p LEFT JOIN _TQ_BATCH_LOG l
           ON l.SOURCE={source} AND l.BATCH_ID=p.LAST_ID",
        table(&db.registry),
        source = lit(&source)
    ))?;
    let mut expected = BTreeMap::new();
    for row in rows {
        let version = required(&row, 0)?.parse::<u64>()?;
        let number = required(&row, 1)?.parse::<u64>()?;
        let last = required(&row, 2)?.parse::<u64>()?;
        let schema =
            publish::previous_format(db, input, last, version, number, required(&row, 3)?)?;
        if !(accepted + 1..id).contains(&last) || expected.insert(number, schema).is_some() {
            return Err("registry: ambiguous or changed pending format".into());
        }
    }
    if expected.is_empty() {
        return Err("registry: missing pending history evidence".into());
    }
    // measure verified both registry layouts and all selected physical
    // formats under this REV. Reuse those observations only in this attempt.
    let missing = expected
        .keys()
        .copied()
        .filter(|n| !measured.contains_key(n))
        .collect::<BTreeSet<_>>();
    let additional = if missing.is_empty() {
        BTreeMap::new()
    } else {
        formats::load_selected(
            db,
            Some(&definition.address),
            &formats::schemas(db),
            &source,
            input,
            &missing,
        )?
    };
    for (number, schema) in &expected {
        if measured.get(number).or_else(|| additional.get(number)) != Some(schema) {
            return Err("registry: changed pending history layout".into());
        }
        definition.validate_history_schema(schema, SchemaProfile::Snowflake)?;
    }
    Ok(expected)
}

fn unselected(db: &Db, source: &str, selected: &BTreeSet<&str>) -> Result<Vec<Address>> {
    let (namespace, _) = source.rsplit_once('.').ok_or("missing input namespace")?;
    let schemas = formats::schemas(db);
    let mut others = Vec::new();
    for row in db.query(&format!(
        "SELECT DISTINCT INPUT_TABLE FROM {} WHERE SOURCE={}",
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
fn probe(db: &Db, probes: &[String]) -> Result<Vec<(u64, String)>> {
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
            measurements.push((required(&row, 1)?.parse()?, required(&row, 2)?.into()));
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
        let digest = digest_sql(&relation, &schema.layout)?;
        probes.push(format!(
            "SELECT {} AS PART_INDEX, N, DIGEST FROM ({digest})",
            probes.len()
        ));
    }

    // A delta can name a subset of branches. Rows in *other* registered
    // carriers for this batch are an undeclared part, even for a newly
    // registered table which has never appeared in a published manifest.
    let others = unselected(db, &source, &selected)?;
    for address in &others {
        probes.push(format!(
            r#"SELECT {} AS PART_INDEX, COUNT(*), '' FROM (SELECT 1 FROM {} WHERE "_batch_id"={id} LIMIT 1)"#,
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

    fn row(id: &str, part: &str) -> Row {
        [
            "raw.S",
            id,
            part,
            "31",
            "delta",
            "false",
            "1700000000000000001",
            "[1]",
            "0",
            "h",
        ]
        .map(|s| Some(s.to_string()))
        .to_vec()
    }

    #[test]
    fn individual_manifest_does_not_infer_numbers_from_row_count() {
        let (_, receipt) = inputs::tests::publication();
        let db = Db::mock(
            receipt.scope,
            Box::new(|sql| {
                assert!(sql.starts_with("SELECT SOURCE,BATCH_ID"));
                assert!(sql.contains("WHERE SOURCE='raw.S' AND BATCH_ID="));
                if sql.contains("AND BATCH_ID=(SELECT MAX(BATCH_ID)") {
                    return Ok(vec![row("50000", "1")]);
                }
                if sql.contains("AND BATCH_ID=35\n") {
                    return Ok(vec![row("35", "1")]);
                }
                assert!(sql.contains("AND BATCH_ID=50001\n"));
                Ok(vec![])
            }),
        );
        assert_eq!(tail(&db, "raw.S").unwrap().unwrap().batch_id, 50000);
        assert_eq!(get(&db, "raw.S", 35).unwrap().unwrap().batch_id, 35);
        assert_eq!(get(&db, "raw.S", 50001).unwrap(), None);
        assert!(manifest(&[row("35", "1")], 34).is_err());
        assert!(manifest(&[row("35", "1"), row("35", "1")], 35).is_err());
        assert!(manifest(&[row("35", "1"), row("36", "1")], 35).is_err());
        assert!(manifest(&[row("1", "1")], 1).is_err());
        assert!(manifest(&[row("0", "1")], 0).is_err());
        let mut partial = row("35", "1");
        partial[7] = Some("[1,2]".into());
        assert!(manifest(&[partial], 35).is_err());
    }

    #[test]
    fn pending_format_requires_the_immutable_witness_even_when_refresh_lags() {
        let (mut plan, receipt) = inputs::tests::publication();
        plan.definition.input = Some(Address {
            database: "raw".into(),
            table: "S".into(),
        });
        let db = Db::mock(
            receipt.scope,
            Box::new(|sql| {
                assert!(sql.starts_with("WITH pending AS"));
                assert!(sql.contains("BATCH_ID>15 AND BATCH_ID<50000"));
                assert!(sql.contains("GROUP BY VERSION, SCHEMA_VERSION"));
                Ok(vec![vec![
                    Some("1".into()),
                    Some("2".into()),
                    Some("29".into()),
                    None,
                ]])
            }),
        );
        let measured = BTreeMap::new();
        assert!(pending_formats(&db, &plan.definition, 15, 16, &measured)
            .unwrap()
            .is_empty());
        assert!(pending_formats(&db, &plan.definition, 15, 15, &measured).is_err());
        assert!(pending_formats(&db, &plan.definition, 15, 50000, &measured).is_err());
    }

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
