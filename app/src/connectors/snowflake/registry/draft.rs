//! A private delivery. A reader of BATCHES never sees these rows until the
//! final transaction commits. These functions run under one optimistic REV.
use super::*;

pub(in super::super) fn prefix(db: &Db, source: &str) -> Result<Vec<HistoryBatch>> {
    let rows = manifest_rows(db, source, &format!("SOURCE={}", lit(source)))?;
    match rows.last() {
        None => Ok(vec![]),
        Some(row) => manifests(&rows, required(row, 1)?.parse()?),
    }
}

/// Read the same formats for the original publication and all retries. Never
/// trust a digest from the caller or skip a physical table for an empty part.
/// None denotes a proven part mismatch. Errors leave the outcome unknown.
pub(in super::super) fn measure(
    db: &Db,
    input: &Address,
    batch: &mut HistoryBatch,
) -> Result<Option<BTreeMap<u64, HistorySchema>>> {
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
    for part in &mut batch.parts {
        let schema = formats
            .get(&part.schema_version)
            .ok_or("missing draft format")?;
        if schema.version != part.version || !selected.insert(schema.address.table.as_str()) {
            return Ok(None);
        }
        let relation = format!(r#"{} WHERE "_batch_id"={id}"#, table(&schema.address));
        let result = db.query(&digest_sql(&relation, &schema.layout)?)?;
        let [row] = result.as_slice() else {
            return Err("registry: missing draft digest".into());
        };
        part.rows = required(row, 0)?.parse()?;
        part.content_hash = required(row, 1)?.into();
    }

    // A delta can name a subset of branches. Rows in *other* registered
    // carriers for this batch are an undeclared part, even for a newly
    // registered table which has never appeared in a published manifest.
    let (namespace, _) = source.rsplit_once('.').ok_or("missing input namespace")?;
    for row in db.query(&format!(
        "SELECT DISTINCT INPUT_TABLE FROM {} WHERE SOURCE={}",
        table(&schemas),
        lit(&source)
    ))? {
        let name = required(&row, 0)?;
        if selected.contains(name) {
            continue;
        }
        let address = Address {
            database: namespace.to_owned(),
            table: name.into(),
        };
        check_addresses(db, [&address])?;
        if name.contains('.') {
            return Err("registry: invalid draft table name".into());
        }
        if !db
            .query(&format!(
                r#"SELECT 1 FROM {} WHERE "_batch_id"={id} LIMIT 1"#,
                table(&address)
            ))?
            .is_empty()
        {
            return Ok(None);
        }
    }
    Ok(Some(formats))
}
