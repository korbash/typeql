//! Consumer-side discovery for multipart state deliveries. Only metadata
//! for (after, through] and the last format of each branch go on the wire.
//! Recheck the accepted prefix against its own immutable manifests and raw
//! bytes. Future parts, including parts not published yet, remain invisible.
use super::super::states::encoded_formats;
use super::*;
use history_hash::Part;

#[cfg(test)]
mod tests;

struct Parts;

impl Aggregate<Part, String> for Parts {
    fn init(&self, _: &mut Context<'_>) -> rusqlite::Result<Part> {
        Ok(Part::default())
    }

    fn step(&self, ctx: &mut Context<'_>, part: &mut Part) -> rusqlite::Result<()> {
        part.push(ctx.get_raw(0).as_blob()?);
        Ok(())
    }

    fn finalize(&self, _: &mut Context<'_>, part: Option<Part>) -> rusqlite::Result<String> {
        Ok(part.unwrap_or_default().digest())
    }
}

fn register(db: &Connection) -> Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8
        | FunctionFlags::SQLITE_DETERMINISTIC
        | FunctionFlags::SQLITE_DIRECTONLY;
    db.create_scalar_function("_tq_state_row", -1, flags, |ctx| {
        let tags = ctx.get_raw(0).as_str()?;
        let values = (1..ctx.len()).map(|i| ctx.get_raw(i));
        Ok(history_hash::row(tags, values).to_vec())
    })?;
    db.create_aggregate_function("_tq_state_digest", 1, flags, Parts)?;
    Ok(())
}

pub(crate) struct Prefix {
    pub registry: HistoryRegistry,
    pub published_at: u64,
    pub published_at_nanos: u32,
    pub available_through: Option<u64>,
    pub observed: BTreeMap<u64, BTreeMap<u64, String>>,
}

fn ordinary_table(db: &Connection, address: &Address) -> Result<Physical> {
    let ordinary: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list
         WHERE schema=? COLLATE NOCASE AND name=? COLLATE NOCASE AND type='table')",
        [&address.database, &address.table],
        |r| r.get(0),
    )?;
    if !ordinary {
        return Err("registry: missing or non-table state input".into());
    }
    inspect_columns(db, address, true)
}

fn load(
    db: &Connection,
    registry: &Address,
    source: &str,
    selected: BTreeSet<u64>,
) -> Result<BTreeMap<u64, HistorySchema>> {
    let schemas = Address {
        database: registry.database.clone(),
        table: "SCHEMAS".into(),
    };
    if names(&ordinary_table(db, registry)?.ordered)
        != [
            "source",
            "batch_id",
            "version",
            "schema_version",
            "kind",
            "breaking",
            "published_at",
            "parts",
            "rows",
            "content_hash",
        ]
        .map(String::from)
        .into()
        || names(&ordinary_table(db, &schemas)?.ordered)
            != [
                "source",
                "schema_version",
                "version",
                "input_table",
                "layout",
                "columns",
            ]
            .map(String::from)
            .into()
    {
        return Err("registry: invalid state BATCHES or SCHEMAS layout".into());
    }
    if selected.is_empty() {
        return Err("registry: no published initial snapshot".into());
    }
    let mut statement = db.prepare(&format!(
        "SELECT s.source,s.schema_version,s.version,s.input_table,s.layout,s.columns,
                EXISTS (SELECT 1 FROM {t} other
                        WHERE other.input_table=s.input_table COLLATE NOCASE
                          AND (other.source IS NOT s.source OR other.version IS NOT s.version))
         FROM {t} s
         WHERE s.source=?1 COLLATE NOCASE
           AND s.schema_version IN (SELECT value FROM json_each(?2))",
        t = table(&schemas)
    ))?;
    let mut rows = statement.query(params![source, serde_json::to_string(&selected)?])?;
    let mut formats = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let id: u64 = row.get(1).map_err(|_| "registry: invalid schema_version")?;
        let version: u64 = row.get(2).map_err(|_| "registry: invalid branch version")?;
        let name: String = row.get(3).map_err(|_| "registry: invalid input_table")?;
        if row.get::<_, String>(0)? != source
            || !selected.contains(&id)
            || formats.contains_key(&id)
            || name.is_empty()
            || name.contains('\0')
            || name.eq_ignore_ascii_case(&schemas.table)
            || name.eq_ignore_ascii_case(&registry.table)
            || row.get::<_, bool>(6)?
        {
            return Err(format!("registry: ambiguous schema {id} or input table owner").into());
        }
        let address = Address {
            database: registry.database.clone(),
            table: name,
        };
        let physical = ordinary_table(db, &address)?;
        formats::check_layout(row.get_ref(4)?.as_str()?, &physical, source, id)?;
        let columns = formats::unique::<String>(row.get_ref(5)?.as_str()?)
            .map_err(|_| "registry: invalid SCHEMAS columns mapping")?;
        let schema = HistorySchema {
            version,
            address,
            layout: physical.layout,
            columns,
        };
        schema
            .validate_state_columns()
            .map_err(|why| format!("registry: {why}"))?;
        formats.insert(id, schema);
    }
    if let Some(id) = selected.iter().find(|id| !formats.contains_key(id)) {
        return Err(format!("registry: missing SCHEMAS format {id}").into());
    }
    Ok(formats)
}

// Each underlying table is read once, even if a later format repackages
// columns within the same branch. The layout order is canonical, not DDL
// order. Sorting the fixed-size SHA256 digests retains duplicate rows.
fn scans(formats: &BTreeMap<u64, HistorySchema>) -> String {
    let mut tables = BTreeMap::new();
    for (&id, format) in formats {
        let (_, ids) = tables
            .entry(format.address.table.to_ascii_lowercase())
            .or_insert_with(|| (format, Vec::new()));
        ids.push(id.to_string());
    }
    union_scans(
        tables
            .into_values()
            .map(|(format, ids)| {
                let fields = format
                    .layout
                    .keys()
                    .map(|column| format!("r.{}", quote(column)))
                    .collect::<Vec<_>>()
                    .join(",");
                let tags: String = format
                    .layout
                    .values()
                    .map(|column| history_hash::affinity_tag(&column.ty))
                    .collect();
                // Exclude drafts before hashing. A row for a published
                // number without the matching table in the manifest is
                // an undeclared part, including a superseded layout.
                format!(
                    "SELECT n.batch_id, p.version, _tq_state_row('{tags}',{fields}) AS h,
                    typeof(r._batch_id) != 'integer' AS invalid
             FROM {} r JOIN numbers n ON n.batch_id = r._batch_id
             LEFT JOIN published p ON p.batch_id=n.batch_id AND p.schema_version IN ({})",
                    table(&format.address),
                    ids.join(",")
                )
            })
            .collect(),
    )
}

fn part(
    row: &rusqlite::Row<'_>,
    batch_id: u64,
    formats: &BTreeMap<u64, HistorySchema>,
) -> Result<(HistoryBatch, Vec<u64>)> {
    let version = row
        .get::<_, u64>(2)
        .map_err(|_| "registry: invalid version")?;
    let schema_version = row
        .get::<_, u64>(3)
        .map_err(|_| "registry: invalid schema_version")?;
    if formats
        .get(&schema_version)
        .is_none_or(|s| s.version != version)
    {
        return Err(format!(
            "registry: batch {batch_id} version {version} does not match schema {schema_version}"
        )
        .into());
    }
    let kind = match row.get_ref(4)?.as_str()? {
        "snapshot" => BatchKind::Snapshot,
        "delta" if batch_id > 1 => BatchKind::Delta,
        "delta" => return Err("registry: first batch must be a snapshot".into()),
        _ => return Err(format!("registry: invalid batch kind at {batch_id}").into()),
    };
    let breaking = match row.get::<_, i64>(5) {
        Ok(0) => false,
        Ok(1) => true,
        _ => return Err(format!("registry: invalid breaking flag at batch {batch_id}").into()),
    };
    let (published_at, published_at_nanos) = timestamp(row.get_ref(6)?, true)?;
    let declared: Vec<u64> = serde_json::from_str(row.get_ref(7)?.as_str()?)
        .map_err(|_| "registry: expected JSON array of branch versions in parts")?;
    let rows = row.get::<_, u64>(8).map_err(|_| "registry: invalid rows")?;
    let content_hash = row
        .get::<_, String>(9)
        .map_err(|_| "registry: invalid content_hash")?;
    if rows != row.get::<_, u64>(10)?
        || content_hash != row.get_ref(11)?.as_str()?
        || row.get::<_, bool>(12)?
    {
        return Err(format!("registry: rows, _batch_id or content_hash mismatch at batch {batch_id} version {version}").into());
    }
    Ok((
        HistoryBatch {
            batch_id,
            kind,
            breaking,
            published_at,
            published_at_nanos,
            parts: vec![HistoryPart {
                version,
                schema_version,
                rows,
                content_hash,
            }],
        },
        declared,
    ))
}

pub(crate) fn discover(
    db: &Connection,
    registry: &Address,
    d: &Definition,
    window: Window,
) -> Result<Prefix> {
    let input = d.input.as_ref().ok_or("registry: missing state input")?;
    let source = input.scan();
    let selected = selected_versions(db, registry, &source, window.through)?;
    let mut formats = load(db, registry, &source, selected)?;
    register(db)?;
    let mut statement = db.prepare(&format!(
        "WITH published AS (
            SELECT * FROM {} WHERE source=?1 COLLATE NOCASE AND batch_id<=?2
         ), numbers AS (
            SELECT DISTINCT batch_id FROM published
         ), observed AS (
            SELECT batch_id,version,count(*) AS physical_rows,
                   _tq_state_digest(h ORDER BY h) AS digest, max(invalid) AS invalid
              FROM ({}) GROUP BY batch_id,version
         )
         SELECT p.source,p.batch_id,p.version,p.schema_version,p.kind,p.breaking,
                p.published_at,p.parts,p.rows,p.content_hash,ifnull(o.physical_rows,0),
                ifnull(o.digest,?3),ifnull(o.invalid,0),
                (SELECT min(batch_id) FROM observed WHERE version IS NULL)
         FROM published p LEFT JOIN observed o USING(batch_id,version)
         ORDER BY p.batch_id,p.version",
        table(registry),
        scans(&formats)
    ))?;
    let empty = Part::default().digest();
    let mut rows = statement.query(params![source, window.through, empty])?;
    let mut saved = if window.after == 0 {
        None
    } else {
        Some(db.prepare(&format!(
            "SELECT MANIFEST,FORMATS FROM {} WHERE GENERATION=? AND BATCH_ID=?",
            table(&d.address.batches())
        ))?)
    };
    let generation = fingerprint(input);
    let mut previous = BTreeMap::new();
    let mut pending = Vec::new();
    let mut used = BTreeSet::new();
    let mut observed = 0;
    let mut digests = BTreeMap::new();
    let mut time = (0, 0);
    let mut next = rows.next()?;
    while let Some(row) = next {
        if let Some(id) = row.get::<_, Option<u64>>(13)? {
            return Err(format!("registry: undeclared state part at batch {id}").into());
        }
        let id = row
            .get::<_, u64>(1)
            .map_err(|_| "registry: invalid batch_id")?;
        if row.get_ref(0)?.as_str()? != source || id != observed + 1 {
            return Err(format!(
                "registry: gap, duplicate or source alias at batch {}",
                observed + 1
            )
            .into());
        }
        let (mut batch, declared) = part(row, id, &formats)?;
        let mut hashes = BTreeMap::from([(batch.parts[0].version, row.get::<_, String>(11)?)]);
        next = rows.next()?;
        while let Some(row) = next.filter(|r| r.get::<_, u64>(1).ok() == Some(id)) {
            let (mut other, versions) = part(row, id, &formats)?;
            if row.get_ref(0)?.as_str()? != source
                || other.kind != batch.kind
                || other.breaking != batch.breaking
                || other.published_at != batch.published_at
                || other.published_at_nanos != batch.published_at_nanos
                || versions != declared
            {
                return Err(format!("registry: inconsistent parts at batch {id}").into());
            }
            hashes.insert(other.parts[0].version, row.get::<_, String>(11)?);
            batch.parts.append(&mut other.parts);
            next = rows.next()?;
        }
        if declared.windows(2).any(|p| p[0] >= p[1])
            || !batch.parts.iter().map(|p| p.version).eq(declared)
        {
            return Err(
                format!("registry: missing, repeated or unexpected parts at batch {id}").into(),
            );
        }
        observed = id;
        time = (batch.published_at, batch.published_at_nanos);
        if id <= window.after {
            let (manifest, layouts): (String, String) = saved
                .as_mut()
                .ok_or("refresh: missing accepted manifests")?
                .query_row(params![generation, id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?
                .ok_or("refresh: missing accepted manifest")?;
            if serde_json::to_string(&batch)? != manifest
                || encoded_formats(&batch, &formats)? != layouts
            {
                return Err(
                    format!("registry: accepted manifest or format changed at batch {id}").into(),
                );
            }
            for p in &batch.parts {
                previous.insert(
                    p.version,
                    formats[&p.schema_version].reference(input, p.schema_version),
                );
            }
        } else {
            used.extend(batch.parts.iter().map(|p| p.schema_version));
            digests.insert(id, hashes);
            pending.push(batch);
        }
    }
    if observed < window.after || observed == 0 {
        return Err("registry: missing accepted batch or initial snapshot".into());
    }
    // A nonempty bound interval pins its own endpoint. Only discovery of a
    // new cut observes the tail, without reading any of its as-yet unused data.
    let mut last = observed;
    if !window.recheck {
        let mut tail = db.prepare(&format!(
            "SELECT DISTINCT source,batch_id FROM {} WHERE source=?1 COLLATE NOCASE
             AND (batch_id>?2 OR typeof(batch_id)<>'integer') ORDER BY batch_id",
            table(registry)
        ))?;
        let mut numbers = tail.query(params![source, observed])?;
        while let Some(row) = numbers.next()? {
            if row.get_ref(0)?.as_str()? != source || row.get::<_, u64>(1).ok() != Some(last + 1) {
                return Err(format!("registry: gap or invalid batch_id after batch {last}").into());
            }
            last += 1;
        }
    }
    used.extend(previous.values().map(|s| s.schema_version));
    formats.retain(|version, _| used.contains(version));
    Ok(Prefix {
        observed: digests,
        registry: HistoryRegistry {
            formats,
            previous,
            batches: pending,
            confirmations: BTreeSet::new(),
        },
        published_at: time.0,
        published_at_nanos: time.1,
        available_through: (last > observed).then_some(last),
    })
}

/// A private, single-number observation. The synthetic rows below exist
/// only as CTEs in the hash query. Ordinary discovery cannot see them.
#[derive(Clone, Debug)]
pub(crate) struct Draft {
    pub batch: HistoryBatch,
    pub formats: BTreeMap<u64, HistorySchema>,
}

pub(crate) fn observe(
    db: &Connection,
    registry: &Address,
    request: &publish::PublishRequest,
    time: Duration,
) -> Result<Draft> {
    let source = &request.source;
    let selected = request.parts.iter().map(|p| p.schema_version).collect();
    let formats = load(db, registry, source, selected)?;
    let names = formats
        .values()
        .map(|f| f.address.table.to_ascii_lowercase())
        .collect::<BTreeSet<_>>();
    // Include old and not-yet-used tables of this supplier. An unlisted
    // branch or an extra physical representation is never a second draft.
    let mut other = db.prepare(&format!(
        "SELECT DISTINCT input_table FROM {}.SCHEMAS WHERE source=? COLLATE NOCASE",
        quote(&registry.database)
    ))?;
    for name in other.query_map([source], |r| r.get::<_, String>(0))? {
        let name = name?;
        if !names.contains(&name.to_ascii_lowercase()) {
            let address = Address {
                database: registry.database.clone(),
                table: name,
            };
            let extra: bool = db.query_row(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM {} WHERE _batch_id=?)",
                    table(&address)
                ),
                [request.batch_id],
                |row| row.get(0),
            )?;
            if extra {
                return Err("registry: undeclared state part".into());
            }
        }
    }

    register(db)?;
    let mut query = db.prepare(&format!(
        "WITH numbers(batch_id) AS (VALUES(?1)), published AS (
            SELECT ?1 batch_id, json_extract(value,'$.version') version,
                   json_extract(value,'$.schema_version') schema_version FROM json_each(?2)
         ), observed AS (
            SELECT version,count(*) AS physical_rows,
                   _tq_state_digest(h ORDER BY h) AS digest,max(invalid) AS invalid
              FROM ({}) GROUP BY version
         )
         SELECT p.version,p.schema_version,ifnull(o.physical_rows,0),ifnull(o.digest,?3),
                ifnull(o.invalid,0)
         FROM published p LEFT JOIN observed o USING(version) ORDER BY p.version",
        scans(&formats)
    ))?;
    let mut rows = query.query(params![
        request.batch_id,
        serde_json::to_string(&request.parts)?,
        Part::default().digest()
    ])?;
    let mut parts = Vec::new();
    while let Some(row) = rows.next()? {
        let part = HistoryPart {
            version: row.get(0)?,
            schema_version: row.get(1)?,
            rows: row.get(2)?,
            content_hash: row.get(3)?,
        };
        if row.get::<_, bool>(4)?
            || formats
                .get(&part.schema_version)
                .is_none_or(|f| f.version != part.version)
        {
            return Err("registry: wrong _batch_id or version".into());
        }
        parts.push(part);
    }
    Ok(Draft {
        batch: HistoryBatch {
            batch_id: request.batch_id,
            kind: request.kind,
            breaking: request.breaking,
            published_at: time.as_secs(),
            published_at_nanos: time.subsec_nanos(),
            parts,
        },
        formats,
    })
}

pub(crate) fn with_draft(
    db: &Connection,
    registry: &Address,
    d: &Definition,
    window: Window,
    draft: &Draft,
) -> Result<Prefix> {
    let id = draft.batch.batch_id;
    if id <= window.after || id > window.through {
        return Err("stale: wait for previous history deliveries".into());
    }
    let mut history = if id == 1 {
        HistoryRegistry::default()
    } else {
        let mut prefix = discover(
            db,
            registry,
            d,
            Window {
                through: id - 1,
                ..window
            },
        )?;
        let last = prefix
            .registry
            .batches
            .last()
            .map_or(window.after, |b| b.batch_id);
        if last != id - 1 || prefix.available_through.is_some() {
            return Err("stale: unexpected history predecessor".into());
        }
        std::mem::take(&mut prefix.registry)
    };
    history.batches.push(draft.batch.clone());
    history.formats.extend(draft.formats.clone());
    Ok(Prefix {
        registry: history,
        observed: BTreeMap::new(),
        published_at: draft.batch.published_at,
        published_at_nanos: draft.batch.published_at_nanos,
        available_through: None,
    })
}
