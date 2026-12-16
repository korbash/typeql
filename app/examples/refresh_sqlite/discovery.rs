//! Read the registry and its complete append-only input inside the caller's
//! transaction. Never infer publication from the last row in the raw table.
mod formats;
pub(super) mod states;
use super::*;
use formats::Format;
use rusqlite::functions::{Aggregate, Context, FunctionFlags};
use rusqlite::types::ValueRef;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

// Hash typed SQLite values *inside SQLite*. Text and blobs can contain NULs.
// The second hash sees exactly one fixed-width digest per row, retaining
// multiplicity. Its order is _seq for batches and digest order for ordinary reads.
fn row_hash(ctx: &Context<'_>) -> rusqlite::Result<Vec<u8>> {
    let mut hash = Sha256::new();
    for i in 0..ctx.len() {
        let value = ctx.get_raw(i);
        match value {
            ValueRef::Null => hash.update([0]),
            ValueRef::Integer(n) => {
                hash.update([1]);
                hash.update(n.to_be_bytes());
            }
            ValueRef::Real(n) => {
                hash.update([2]);
                hash.update(n.to_be_bytes());
            }
            ValueRef::Text(s) | ValueRef::Blob(s) => {
                hash.update([if matches!(value, ValueRef::Text(_)) {
                    3
                } else {
                    4
                }]);
                hash.update((s.len() as u64).to_be_bytes());
                hash.update(s);
            }
        }
    }
    Ok(hash.finalize().to_vec())
}

struct RowHashes;

impl Aggregate<Sha256, String> for RowHashes {
    fn init(&self, _: &mut Context<'_>) -> rusqlite::Result<Sha256> {
        Ok(Sha256::new())
    }

    fn step(&self, ctx: &mut Context<'_>, hash: &mut Sha256) -> rusqlite::Result<()> {
        hash.update(ctx.get_raw(0).as_blob()?);
        Ok(())
    }

    fn finalize(&self, _: &mut Context<'_>, hash: Option<Sha256>) -> rusqlite::Result<String> {
        Ok(format!("{:x}", hash.unwrap_or_default().finalize()))
    }
}

fn register_hashes(db: &Connection) -> Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8
        | FunctionFlags::SQLITE_DETERMINISTIC
        | FunctionFlags::SQLITE_DIRECTONLY;
    db.create_scalar_function("_tq_row_hash", -1, flags, row_hash)?;
    db.create_aggregate_function("_tq_row_hashes", 1, flags, RowHashes)?;
    Ok(())
}

type Schema = Vec<(String, String)>;

#[derive(Clone)]
struct Physical {
    ordered: Schema,
    layout: BTreeMap<String, SchemaColumn>,
}

pub(super) fn schema(db: &Connection, address: &Address) -> Result<Schema> {
    Ok(inspect(db, address)?.ordered)
}

fn inspect(db: &Connection, address: &Address) -> Result<Physical> {
    inspect_columns(db, address, false)
}

// Histories require a declared NOT NULL on both columns even when no
// states have arrived yet. A rowid alias can synthesize a missing ID.
fn inspect_columns(db: &Connection, address: &Address, history: bool) -> Result<Physical> {
    let mut query = db.prepare(
        r#"SELECT name, type, hidden, "notnull", pk FROM pragma_table_xinfo(?1, ?2) ORDER BY cid"#,
    )?;
    let mut rows = query.query([&address.table, &address.database])?;
    let mut ordered = Vec::new();
    let mut layout = BTreeMap::new();
    let mut primary = Vec::new();
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let (_, collation, ..) = db.column_metadata(
            Some(address.database.as_str()),
            address.table.as_str(),
            name.as_str(),
        )?;
        if row.get::<_, i64>(2)? != 0
            || collation.is_some_and(|s| !s.to_bytes().eq_ignore_ascii_case(b"BINARY"))
        {
            return Err("registry: require ordinary columns with BINARY collation".into());
        }
        let ty: String = row.get(1)?;
        if row.get::<_, i64>(4)? != 0 {
            primary.push(name.clone());
        }
        let nullable = !row.get::<_, bool>(3)?;
        ordered.push((name.clone(), ty.clone()));
        layout.insert(name, SchemaColumn { ty, nullable });
    }
    if ordered.is_empty() {
        return Err("registry: missing input table".into());
    }
    // A rowid alias is non-null even if table_xinfo reports notnull=0.
    // INTEGER PRIMARY KEY DESC and composite keys have a separate index.
    if let [key] = primary.as_slice() {
        let col = layout.get_mut(key).expect("primary column inspected");
        if !history && col.nullable && col.ty.eq_ignore_ascii_case("INTEGER") {
            col.nullable = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_index_list(?1,?2) WHERE origin='pk')",
                [&address.table, &address.database],
                |r| r.get(0),
            )?;
        }
    }
    Ok(Physical { ordered, layout })
}

pub(super) fn stored_columns(
    db: &Connection,
    d: &Definition,
) -> Result<BTreeMap<String, SchemaColumn>> {
    let columns = inspect_columns(db, &d.address, d.history.is_some())?.layout;
    if d.history.is_some() {
        for name in ["id", "revision"] {
            let slot = d
                .slots
                .iter()
                .find(|s| s.name == name)
                .ok_or("missing history key slot")?;
            let ty = storage::affinity(slot)?;
            if columns.get(name).is_none_or(|c| c.nullable || c.ty != ty) {
                return Err(format!("refresh: {} requires {name} {ty} NOT NULL", d.target).into());
            }
        }
    }
    Ok(columns)
}

fn row_columns(schema: &Schema) -> String {
    schema
        .iter()
        .map(|(name, _)| format!("r.{}", quote(name)))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn table_fingerprint(db: &Connection, address: &Address) -> Result<String> {
    register_hashes(db)?;
    let columns = schema(db, address)?;
    let digest: String = db.query_row(
        &format!(
            "SELECT _tq_row_hashes(h ORDER BY h) FROM
               (SELECT _tq_row_hash({}) AS h FROM {} AS r)",
            row_columns(&columns),
            table(address)
        ),
        [],
        |row| row.get(0),
    )?;
    Ok(fingerprint(&(address, columns, digest)))
}

fn names(columns: &Schema) -> BTreeSet<String> {
    columns
        .iter()
        .map(|(name, _)| name.to_ascii_lowercase())
        .collect()
}

fn timestamp(value: ValueRef<'_>, precise: bool) -> Result<(u64, u32)> {
    let invalid = "registry: invalid published_at timestamp";
    let (seconds, nanos) = match value {
        ValueRef::Integer(t) => (t, 0),
        ValueRef::Text(raw) => {
            let text = std::str::from_utf8(raw).map_err(|_| invalid)?;
            if precise
                && text
                    .get(19..)
                    .and_then(|s| s.strip_prefix('.'))
                    .is_some_and(|s| s.bytes().take_while(u8::is_ascii_digit).count() > 9)
            {
                return Err(invalid.into());
            }
            let time = chrono::DateTime::parse_from_rfc3339(text).map_err(|_| invalid)?;
            (time.timestamp(), time.timestamp_subsec_nanos())
        }
        _ => return Err(invalid.into()),
    };
    // A fact's first publication must be exactly representable as tq.Time.
    // Preserve second-only metadata when comparing legacy receipts.
    if seconds < 0 || (precise && (seconds > 253_402_300_799 || nanos >= 1_000_000_000)) {
        return Err(invalid.into());
    }
    Ok((seconds as u64, if precise { nanos } else { 0 }))
}

/// Decode the pinned interval in order, loading each format once inside
/// the same transaction as the recheck.
pub(super) fn deliveries(
    db: &Connection,
    d: &Definition,
    settings: &Settings,
    batches: &[Batch],
) -> Result<Vec<String>> {
    let versioned = formats::versioned(db, &settings.registry)?;
    let versions = batches.iter().filter_map(|b| b.schema_version).collect();
    let formats = formats::load(db, d, versioned.then_some(&versions))?;
    batches
        .iter()
        .map(|batch| {
            let format = batch
                .schema_version
                .and_then(|v| formats.get(&v))
                .ok_or("registry: missing delivery format")?;
            if batch.format != format.digest {
                return Err("stale: delivery format changed".into());
            }
            format.select(d, !versioned, batch.batch_id)
        })
        .collect()
}

pub(super) fn selected_versions(
    db: &Connection,
    registry: &Address,
    source: &str,
    through: u64,
) -> Result<BTreeSet<u64>> {
    // A future batch can reference a format this consumer cannot yet read.
    // Look up only the distinct formats in the selected prefix and history.
    let mut query = db.prepare(&format!(
        "SELECT DISTINCT schema_version, typeof(schema_version) FROM {}
         WHERE source COLLATE NOCASE = ?1 AND batch_id <= ?2",
        table(registry)
    ))?;
    let mut rows = query.query(params![source, through])?;
    let mut selected = BTreeSet::new();
    while let Some(row) = rows.next()? {
        let version = row
            .get::<_, u64>(0)
            .ok()
            .filter(|v| *v > 0)
            .ok_or("registry: invalid schema_version")?;
        selected.insert(version);
    }
    Ok(selected)
}

fn operations(versions: &str, format: &Format, multiple: bool) -> String {
    // When each branch reads a different table, drive it from that table
    // and look up its batch by (source, batch_id). Otherwise SQLite can
    // scan the entire registry prefix once per historical format.
    let join = if multiple { "CROSS JOIN" } else { "JOIN" };
    format!(
        "SELECT r._batch_id AS id, r._seq AS seq,
                CASE WHEN typeof(r._seq) = 'integer'
                     AND r._seq BETWEEN 1 AND p.rows THEN r._seq END AS valid_seq,
                (typeof(r._batch_id) != 'integer'
                    OR (r._op IS NOT 'update' AND (r._op IS NOT 'delete' OR p.kind = 'snapshot'))
                    {}) AS invalid,
                _tq_row_hash({}) AS h
         FROM {} AS r {join} published AS p ON r._batch_id = p.batch_id
         WHERE p.source = ?1 AND p.batch_id <= ?3 AND p.format_id IN ({versions})",
        format.invalid_key,
        row_columns(&format.columns),
        table(&format.wire.address)
    )
}

// Batch limits cap newly acquired metadata. The immutable prefix can span
// more formats than SQLite permits in a single compound SELECT.
pub(super) fn union_scans(mut scans: Vec<String>) -> String {
    const FANOUT: usize = 128;
    while scans.len() > FANOUT {
        scans = scans
            .chunks(FANOUT)
            .map(|part| format!("SELECT * FROM ({})", part.join(" UNION ALL ")))
            .collect();
    }
    scans.join(" UNION ALL ")
}

pub(super) struct Window {
    pub after: u64,
    pub through: u64,
    pub recheck: bool,
}

// A direct non-fact Batch keeps its legacy fingerprint. Preserve the full
// physical declaration separately, including NULL and the registry mode.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FirstSchema {
    pub layout: String,
    pub registered: bool,
}

pub(super) struct Prefix {
    pub through: u64,
    pub published_at: u64,
    pub published_at_nanos: u32,
    pub batches: Vec<Batch>,
    pub available_through: Option<u64>,
    pub schemas: Option<SchemaRegistry>,
    pub first_schema: FirstSchema,
}

pub(super) fn discover(
    db: &Connection,
    registry: &Address,
    definition: &Definition,
    accepted: &mut dyn Iterator<Item = Result<Batch>>,
    window: Window,
) -> Result<Prefix> {
    let input = definition
        .input
        .as_ref()
        .ok_or("registry: missing input address")?;
    let source = format!("{}.{}", input.database, input.table);
    let versioned = formats::versioned(db, registry)?;
    let versions = versioned
        .then(|| selected_versions(db, registry, &source, window.through))
        .transpose()?;
    let formats = formats::load(db, definition, versions.as_ref())?;
    if formats.is_empty() {
        return Err("registry: no published initial snapshot".into());
    }
    register_hashes(db)?;

    // Join to the registry before inspecting operations: even malformed rows
    // are invisible until publication. Keep the left side for empty snapshots.
    // Count contiguous registry numbers beyond the selected prefix on initial
    // discovery only. Neither read nor attest operations in that tail.
    let version = if versioned { "schema_version" } else { "1" };
    // The outer scan checks case aliases. The inner exact-source predicate
    // can use the supplier's BINARY (source, batch_id) index. Aggregate once
    // across tables to avoid opening a separate sorter for each format.
    // Different mappings on one physical table can share a scan when
    // they check the same key. Fingerprint the actual raw columns.
    let mut groups = BTreeMap::new();
    for (version, format) in &formats {
        let (_, versions) = groups
            .entry((&format.wire.address, &format.invalid_key))
            .or_insert_with(|| (format, Vec::new()));
        versions.push(version.to_string());
    }
    let multiple = groups.len() > 1;
    let scans = groups
        .into_values()
        .map(|(format, versions)| operations(&versions.join(","), format, multiple))
        .collect();
    let mut query = db.prepare(&format!(
        "WITH published AS (
           SELECT *, {version} AS format_id FROM {} WHERE source COLLATE NOCASE = ?1
             AND (?2 IS NULL OR batch_id <= ?2)
         ), matched AS ({}), operations AS (
           SELECT id, count(*) AS n, count(DISTINCT valid_seq) AS valid_seq,
                  count(*) FILTER (WHERE invalid) AS invalid,
                  _tq_row_hashes(h ORDER BY seq) AS digest
           FROM matched GROUP BY id
         )
         SELECT p.source, p.batch_id, p.kind, p.breaking, p.rows, p.published_at,
                CASE WHEN p.batch_id <= ?3 THEN
                    _tq_row_hash(p.source, p.batch_id, p.kind, p.breaking, p.rows, p.published_at) END,
                coalesce(o.n, 0), coalesce(o.valid_seq, 0), coalesce(o.invalid, 0), o.digest,
                p.format_id
         FROM published AS p LEFT JOIN operations AS o ON p.batch_id = o.id
         ORDER BY p.batch_id",
        table(registry),
        union_scans(scans)
    ))?;
    let mut rows = query.query(params![
        source,
        window.recheck.then_some(window.through),
        window.through
    ])?;
    let mut seen = 0_u64;
    let mut last = None;
    let mut batches = Vec::new();
    let mut previous = None;
    let mut checked = BTreeSet::new();
    let mut first_schema = None;
    let mut original = accepted.next().transpose()?;
    while let Some(row) = rows.next()? {
        if row.get::<_, String>(0)? != source {
            return Err("registry: ambiguous source spelling".into());
        }
        let batch_id = row
            .get::<_, i64>(1)
            .map_err(|_| "registry: invalid batch_id")?;
        if u64::try_from(batch_id).ok() != Some(seen + 1) {
            return Err(format!("registry: gap or duplicate at batch {}", seen + 1).into());
        }
        seen += 1;
        if seen > window.through {
            continue;
        }
        let kind = match row
            .get::<_, String>(2)
            .map_err(|_| "registry: invalid kind")?
            .as_str()
        {
            "snapshot" => BatchKind::Snapshot,
            "delta" if seen > 1 => BatchKind::Delta,
            "delta" => return Err("registry: first batch must be a snapshot".into()),
            _ => return Err(format!("registry: invalid kind at batch {batch_id}").into()),
        };
        let breaking = match row.get::<_, i64>(3) {
            Ok(0) => false,
            Ok(1) => true,
            _ => return Err(format!("registry: invalid breaking flag at batch {batch_id}").into()),
        };
        let count = row.get::<_, i64>(4).map_err(|_| "registry: invalid rows")?;
        if count < 0 {
            return Err(format!("registry: invalid rows at batch {batch_id}").into());
        }
        if row.get::<_, i64>(7)? != count {
            return Err(format!(
                "registry: batch {batch_id} rows mismatch, retry once fully visible"
            )
            .into());
        }
        if row.get::<_, i64>(8)? != count || row.get::<_, i64>(9)? != 0 {
            return Err(
                format!("registry: invalid _seq, operation or key at batch {batch_id}").into(),
            );
        }
        let header: Vec<u8> = row.get(6)?;
        let digest: Option<String> = row.get(10)?;
        let version: u64 = row.get(11)?;
        let format = formats.get(&version).ok_or("registry: format not found")?;
        if seen == 1 {
            first_schema = Some(FirstSchema {
                layout: fingerprint(&(&format.wire.address, &format.wire.columns)),
                registered: versioned,
            });
        }
        let (published_at, published_at_nanos) =
            timestamp(row.get_ref(5)?, definition.fact.is_some())?;
        let batch = Batch {
            batch_id: batch_id as u64,
            kind,
            breaking,
            rows: count as u64,
            published_at,
            published_at_nanos,
            schema_version: format.digest.as_ref().map(|_| version),
            format: format.digest.clone(),
            fingerprint: match &format.digest {
                Some(id) => fingerprint(&(id, &header, &digest)),
                None => fingerprint(&(&format.columns, &header, &digest)),
            },
        };
        // One scope can contain receipts written both before and after the
        // registry upgrade. Check every representation, in batch order.
        if original.as_ref().is_some_and(|b| b.batch_id != seen) {
            return Err("registry: inconsistent shared batch history".into());
        }
        if seen <= window.after && original.is_none() {
            return Err("refresh: accepted batch history unavailable".into());
        }
        while let Some(saved) = original.as_ref().filter(|b| b.batch_id == seen) {
            if saved != &batch {
                let legacy = versioned
                    && format.accepts_legacy
                    && saved.schema_version.is_none()
                    && saved
                        == &Batch {
                            schema_version: None,
                            format: None,
                            fingerprint: fingerprint(&(&format.columns, &header, &digest)),
                            ..batch.clone()
                        };
                if !legacy {
                    return Err(format!(
                        "registry: replay fingerprint mismatch at batch {batch_id}"
                    )
                    .into());
                }
            }
            original = accepted.next().transpose()?;
        }
        last = Some((batch.batch_id, batch.published_at, batch.published_at_nanos));
        if seen > window.after {
            batches.push(batch);
        } else {
            if checked.insert(version) {
                format.check_history(definition)?;
            }
            if seen == window.after {
                previous = Some(batch);
            }
        }
    }
    if seen < window.after || original.is_some() {
        return Err("registry: previously accepted history is missing".into());
    }
    let (through, published_at, published_at_nanos) =
        last.ok_or("registry: no published initial snapshot")?;
    // Keep only the predecessor and the selected interval on the wire,
    // independently of the size of the verified historical prefix.
    let schemas = if versioned || definition.fact.is_some() {
        let versions: BTreeSet<_> = previous
            .iter()
            .chain(&batches)
            .filter_map(|b| b.schema_version)
            .collect();
        Some(SchemaRegistry {
            direct: !versioned,
            previous,
            formats: formats
                .into_iter()
                .filter(|(version, _)| versions.contains(version))
                .map(|(version, format)| (version, format.wire))
                .collect(),
            confirmations: BTreeSet::new(),
        })
    } else {
        None
    };
    Ok(Prefix {
        first_schema: first_schema.ok_or("registry: no published initial snapshot")?,
        schemas,
        through,
        published_at,
        published_at_nanos,
        batches,
        available_through: (seen > through).then_some(seen),
    })
}

#[cfg(test)]
mod tests {
    mod deliveries;
    use super::*;

    fn discover(
        db: &Connection,
        registry: &Address,
        definition: &Definition,
        accepted: &[Batch],
    ) -> Result<Vec<Batch>> {
        let window = Window {
            after: accepted.len() as u64,
            through: MAX_BATCHES,
            recheck: false,
        };
        let prefix = super::discover(
            db,
            registry,
            definition,
            &mut accepted.iter().cloned().map(Ok),
            window,
        )?;
        validate_pending(definition, &prefix)?;
        Ok(prefix.batches)
    }

    fn validate_pending(d: &Definition, prefix: &Prefix) -> Result<()> {
        if let Some(registry) = &prefix.schemas {
            for b in &prefix.batches {
                d.validate_input_schema(
                    &registry.formats[&b.schema_version.unwrap()],
                    registry.direct,
                    SchemaProfile::Sqlite,
                )
                .map_err(|reason| format!("batch {}: {reason}", b.batch_id))?;
            }
        }
        Ok(())
    }

    fn raw(name: &str) -> Address {
        Address {
            database: "raw".into(),
            table: name.into(),
        }
    }

    fn fixture() -> Result<(Connection, Definition)> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "ATTACH ':memory:' AS raw;
             CREATE TABLE raw.BATCHES(source,batch_id,kind,breaking,rows,published_at);
             CREATE TABLE raw.T(_batch_id,_seq,_op,ID,V,_updated_at);",
        )?;
        let def = Definition {
            target: "test.T".into(),
            refresh_semantics: None,
            address: Address {
                database: "main".into(),
                table: "T".into(),
            },
            key: vec!["ID".into()],
            fixed_key_role: None,
            key_proof: None,
            single_row: None,
            domain: "domain".into(),
            slots: ["ID", "V"]
                .into_iter()
                .map(|name| Slot {
                    name: name.into(),
                    ty: "int".into(),
                    nullable: name == "V",
                    formula: name.into(),
                })
                .collect(),
            contract: "contract".into(),
            catalogs: Default::default(),
            input: Some(raw("T")),
            fact: None,
            history: None,
            on_schema_change: Default::default(),
            mode: Mode::Ingest,
            every: None,
            max_lag: None,
        };
        Ok((db, def))
    }

    #[test]
    fn published_prefix_and_atomic_visibility() -> Result<()> {
        let (db, def) = fixture()?;
        let read = |previous: &[Batch]| discover(&db, &raw("BATCHES"), &def, previous);
        db.execute_batch(
            "INSERT INTO raw.T VALUES(2,1,'update',1,NULL,NULL);
             INSERT INTO raw.BATCHES VALUES('raw.Other',42,'delta',0,2,1);",
        )?;
        assert!(read(&[]).is_err());
        db.execute_batch(
            "INSERT INTO raw.BATCHES VALUES('raw.T',1,'snapshot',0,0,'2026-01-01T00:00:00Z');",
        )?;
        let mut accepted = read(&[])?;
        assert_eq!(accepted.len(), 1);
        assert_eq!(accepted[0].rows, 0);
        assert_eq!(accepted[0].published_at, 1767225600);
        assert!(read(&accepted)?.is_empty());
        db.execute_batch("INSERT INTO raw.BATCHES VALUES('raw.T',2,'delta',1,2,1767225601)")?;
        assert!(read(&accepted)
            .unwrap_err()
            .to_string()
            .contains("rows mismatch"));
        db.execute_batch("INSERT INTO raw.T VALUES(2,2,'update',1,5,9)")?;
        accepted.extend(read(&accepted)?);
        assert_eq!(accepted.len(), 2);
        assert!(accepted[1].breaking);
        assert!(read(&accepted)?.is_empty());
        // The last update would conceal a change if only final rows were hashed.
        for change in [
            "UPDATE raw.T SET V=3 WHERE _seq=1",
            "UPDATE raw.T SET _updated_at=10 WHERE _seq=2",
            "UPDATE raw.BATCHES SET breaking=1 WHERE batch_id=1",
            "UPDATE raw.BATCHES SET published_at=1767225600 WHERE batch_id=1",
            "DELETE FROM raw.BATCHES WHERE batch_id=2",
        ] {
            db.execute_batch("SAVEPOINT replay")?;
            db.execute_batch(change)?;
            assert!(read(&accepted).is_err(), "{change}");
            db.execute_batch("ROLLBACK TO replay; RELEASE replay")?;
        }
        Ok(())
    }

    #[test]
    fn reject_invalid_publications_before_applying() -> Result<()> {
        let (db, def) = fixture()?;
        let read = || discover(&db, &raw("BATCHES"), &def, &[]);
        db.execute_batch(
            "INSERT INTO raw.BATCHES VALUES('raw.T',1,'snapshot',0,2,0);
             INSERT INTO raw.T VALUES(1,2,'update',2,NULL,NULL),(1,1,'update',1,1,NULL);",
        )?;
        assert_eq!(read()?.len(), 1);
        for change in [
            "UPDATE raw.BATCHES SET kind='delta'",
            "UPDATE raw.BATCHES SET breaking=2",
            "UPDATE raw.BATCHES SET batch_id=2",
            "UPDATE raw.BATCHES SET rows=2.0",
            "UPDATE raw.BATCHES SET rows=-1",
            "UPDATE raw.BATCHES SET published_at=NULL",
            "INSERT INTO raw.BATCHES SELECT * FROM raw.BATCHES",
            "INSERT INTO raw.BATCHES VALUES('RAW.t',2,'delta',1,0,1)",
            "INSERT INTO raw.BATCHES VALUES('raw.T',3,'snapshot',1,0,1)",
            "UPDATE raw.T SET _seq=1",
            "UPDATE raw.T SET _seq=3 WHERE _seq=2",
            "UPDATE raw.T SET _seq=2.0 WHERE _seq=2",
            "UPDATE raw.T SET _op='delete'",
            "UPDATE raw.T SET _op=NULL",
            "UPDATE raw.T SET ID=NULL",
            "ALTER TABLE raw.T ADD COLUMN extra",
            "ALTER TABLE raw.T RENAME COLUMN V TO amount",
            "ALTER TABLE raw.BATCHES RENAME COLUMN source TO address",
        ] {
            db.execute_batch("SAVEPOINT bad")?;
            db.execute_batch(change)?;
            assert!(read().is_err(), "{change}");
            db.execute_batch("ROLLBACK TO bad; RELEASE bad")?;
        }
        Ok(())
    }

    #[test]
    fn nullable_key_components_survive_discovery() -> Result<()> {
        let (db, mut def) = fixture()?;
        db.execute_batch(
            "INSERT INTO raw.BATCHES VALUES('raw.T',1,'snapshot',0,1,1);
             INSERT INTO raw.T VALUES(1,1,'update',1,NULL,NULL);",
        )?;
        def.key.push("V".into());
        let pending = discover(&db, &raw("BATCHES"), &def, &[])?;
        assert_eq!(pending[0].rows, 1);
        def.key.remove(0);
        assert!(discover(&db, &raw("BATCHES"), &def, &[]).is_err());
        def.fixed_key_role = Some("tenant A".into());
        assert_eq!(discover(&db, &raw("BATCHES"), &def, &[])?[0].rows, 1);
        def.slots[1].nullable = false;
        assert!(discover(&db, &raw("BATCHES"), &def, &[]).is_err());
        Ok(())
    }

    #[test]
    fn sqlite_identifier_and_collation_contract() -> Result<()> {
        let (db, mut def) = fixture()?;
        db.execute_batch(
            "INSERT INTO raw.BATCHES VALUES('raw.T',1,'snapshot',0,0,0);
             ALTER TABLE raw.T DROP COLUMN _updated_at;",
        )?;
        discover(&db, &raw("BATCHES"), &def, &[])?;
        let mut extra = def.slots[0].clone();
        for name in ["id", "_SeQ", "_UPDATED_AT", "updated_At"] {
            extra.name = name.into();
            def.slots.push(extra.clone());
            assert!(discover(&db, &raw("BATCHES"), &def, &[]).is_err());
            def.slots.pop();
        }
        db.execute_batch(
            "ALTER TABLE raw.T DROP COLUMN V;
             ALTER TABLE raw.T ADD COLUMN V TEXT COLLATE NOCASE",
        )?;
        assert!(discover(&db, &raw("BATCHES"), &def, &[]).is_err());
        Ok(())
    }

    #[test]
    fn ordinary_fingerprint_is_an_unordered_typed_multiset() -> Result<()> {
        let (db, _) = fixture()?;
        let digest = || table_fingerprint(&db, &raw("S"));
        db.execute_batch(
            "CREATE TABLE raw.S(a,b);
             INSERT INTO raw.S VALUES(1,'ab'),(2,'c')",
        )?;
        let initial = digest()?;
        db.execute_batch("DELETE FROM raw.S; INSERT INTO raw.S VALUES(2,'c'),(1,'ab')")?;
        assert_eq!(initial, digest()?);
        db.execute_batch("INSERT INTO raw.S VALUES(1,'ab')")?;
        assert_ne!(initial, digest()?);
        db.execute_batch("DELETE FROM raw.S WHERE rowid=3; UPDATE raw.S SET b=CAST(b AS BLOB)")?;
        assert_ne!(initial, digest()?);
        Ok(())
    }
}
