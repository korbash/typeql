//! Reconstruct batches by number, independently of the physical table names.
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

pub(crate) fn load(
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
            "breaking",
            "published_at",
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
        return Err(
            "registry: expected history v4 BATCHES (source, batch_id, breaking, published_at, rows, content_hash) and SCHEMAS layouts".into(),
        );
    }
    if selected.is_empty() {
        return Err("registry: no published initial batch".into());
    }
    let mut statement = db.prepare(&format!(
        "SELECT s.source,s.schema_version,s.version,s.input_table,s.layout,s.columns,
                EXISTS (SELECT 1 FROM {t} other
                        WHERE other.input_table=s.input_table COLLATE NOCASE
                          AND (other.source IS NOT s.source OR other.schema_version IS NOT s.schema_version))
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

pub(crate) fn row_digest(format: &HistorySchema) -> String {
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
    format!("_tq_state_row('{tags}',{fields})")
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
                let digest = row_digest(format);
                // Exclude drafts before hashing. A row for a published
                // number without the matching table in the manifest is
                // an undeclared part, including a superseded layout.
                format!(
                    "SELECT n.batch_id, p.version, {digest} AS h,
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

// The registry describes a whole batch. Resolve the physical sources
// independently from SCHEMAS, including rows omitted from a producer request.
fn contents(
    db: &Connection,
    formats: &BTreeMap<u64, HistorySchema>,
    id: u64,
) -> Result<Vec<HistoryPart>> {
    let mut parts = Vec::new();
    for (&number, format) in formats {
        let sql=format!("SELECT count(*),_tq_state_digest(h ORDER BY h),coalesce(max(invalid),0) FROM (SELECT {} AS h,typeof(r._batch_id) != 'integer' AS invalid FROM {} r WHERE r._batch_id=?)",row_digest(format),table(&format.address));
        let (rows, content_hash, invalid): (u64, String, bool) =
            db.query_row(&sql, [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        if invalid {
            return Err(format!("registry: invalid _batch_id at batch {id}").into());
        }
        if rows > 0 {
            parts.push(HistoryPart {
                version: format.version,
                schema_version: number,
                rows,
                content_hash,
            });
        }
    }
    parts.sort_unstable_by_key(|p| p.version);
    Ok(parts)
}

pub(crate) enum Input<'a> {
    Published,
    Standalone,
    Http(&'a Draft),
}

pub(crate) fn discover(
    db: &Connection,
    registry: &Address,
    d: &Definition,
    window: Window,
    previous: BTreeMap<u64, SchemaRef>,
    mode: Input<'_>,
) -> Result<Prefix> {
    let input = d.input.as_ref().ok_or("registry: missing state input")?;
    let source = input.scan();
    let selected = selected_versions(db, registry, &source, window.through)?;
    let mut formats = load(db, registry, &source, selected)?;
    register(db)?;
    let mut headers = table(registry);
    if matches!(mode, Input::Standalone) {
        let last: u64 = db.query_row(
            &format!("SELECT coalesce(max(batch_id),0) FROM {headers} WHERE source=?"),
            [&source],
            |r| r.get(0),
        )?;
        if last != window.after {
            return Err(
                "registry: BATCHES must match the history head, stage requests in _TQ_DRAFTS"
                    .into(),
            );
        }
        if storage::exists(db, &registry.database, "_TQ_DRAFTS")? {
            headers = format!("{}._TQ_DRAFTS", quote(&registry.database));
        }
    }
    let mut statement = db.prepare(&format!(
        "SELECT source,batch_id,breaking,published_at,rows,content_hash FROM {headers} WHERE source=?1 AND batch_id<=?2 AND batch_id>?3 ORDER BY batch_id"))?;
    let mut rows = statement.query(params![source, window.through, window.after])?;
    let mut deliveries = Vec::new();
    let mut used = BTreeSet::new();
    let mut observed = window.after;
    let mut digests = BTreeMap::new();
    let mut time = (0, 0);
    if let Input::Http(draft) = mode {
        if draft.batch.batch_id != observed + 1 {
            return Err("stale: wrong predecessor".into());
        }
        deliveries.push(draft.batch.clone());
        time = (draft.batch.published_at, draft.batch.published_at_nanos);
        observed += 1;
    } else {
        while let Some(row) = rows.next()? {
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
            let breaking = match row.get::<_, i64>(2)? {
                0 => false,
                1 => true,
                _ => return Err(format!("registry: invalid breaking flag at batch {id}").into()),
            };
            let (published_at, published_at_nanos) = timestamp(row.get_ref(3)?, true)?;
            let batch = HistoryBatch {
                batch_id: id,
                breaking,
                published_at,
                published_at_nanos,
                parts: contents(db, &formats, id)?,
            };
            if row.get::<_, u64>(4)? != batch.parts.iter().map(|p| p.rows).sum::<u64>()
                || row.get::<_, String>(5)? != batch.content_hash()
            {
                return Err(format!(
                    "registry: rows, _batch_id or content_hash mismatch at batch {id}"
                )
                .into());
            }
            let hashes = batch
                .parts
                .iter()
                .map(|p| (p.version, p.content_hash.clone()))
                .collect();
            observed = id;
            time = (batch.published_at, batch.published_at_nanos);
            digests.insert(id, hashes);
            deliveries.push(batch);
        }
    }
    if observed == 0 {
        return Err("registry: missing initial batch".into());
    }
    if deliveries.is_empty() {
        let last = db.query_row(
            &format!(
                "SELECT published_at FROM {} WHERE source=? AND batch_id=?",
                table(registry)
            ),
            params![source, observed],
            |r| r.get::<_, rusqlite::types::Value>(0),
        )?;
        time = timestamp((&last).into(), true)?;
    }
    used.extend(
        deliveries
            .iter()
            .flat_map(|b| b.parts.iter().map(|p| p.schema_version)),
    );
    used.extend(previous.values().map(|s| s.schema_version));
    formats.retain(|version, _| used.contains(version));
    Ok(Prefix {
        observed: digests,
        registry: HistoryRegistry {
            formats,
            previous,
            batches: deliveries,
            confirmations: BTreeSet::new(),
        },
        published_at: time.0,
        published_at_nanos: time.1,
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
        "SELECT input_table FROM {}.SCHEMAS WHERE source=? COLLATE NOCASE",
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
            breaking: request.breaking,
            published_at: time.as_secs(),
            published_at_nanos: time.subsec_nanos(),
            parts,
        },
        formats,
    })
}
