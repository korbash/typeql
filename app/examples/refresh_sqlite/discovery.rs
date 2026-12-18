//! Read the registry and its complete append-only input inside the caller's
//! transaction. Never infer publication from the last row in the raw table.
mod formats;
pub(super) mod states;
use super::*;
use rusqlite::functions::{Aggregate, Context, FunctionFlags};
use rusqlite::types::ValueRef;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

// Hash typed SQLite values *inside SQLite*. Text and blobs can contain NULs.
// The second hash sees exactly one fixed-width digest per row, retaining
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
        let col = layout
            .get_mut(key)
            .ok_or("registry: missing primary column")?;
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

fn row_columns(schema: &Schema, managed: Option<&Definition>) -> String {
    schema
        .iter()
        .filter(|(name, ty)| {
            // STRICT targets use TEXT. Their saved slot contract, not
            // the text's contents, identifies document columns.
            history_hash::affinity_tag(ty) != 'J'
                && !managed.is_some_and(|d| {
                    d.slots
                        .iter()
                        .any(|slot| slot.name == *name && slot.ty == "variant")
                })
        })
        .map(|(name, _)| format!("r.{}", quote(name)))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn table_fingerprint(db: &Connection, address: &Address) -> Result<String> {
    fingerprint_rows(db, address, None)
}

pub(super) fn fingerprint_rows(
    db: &Connection,
    address: &Address,
    managed: Option<&Definition>,
) -> Result<String> {
    register_hashes(db)?;
    let columns = schema(db, address)?;
    let digest: String = db.query_row(
        &format!(
            "SELECT _tq_row_hashes(h ORDER BY h) FROM
               (SELECT _tq_row_hash({}) AS h FROM {} AS r)",
            row_columns(&columns, managed),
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
pub(super) fn selected_versions(
    db: &Connection,
    registry: &Address,
    source: &str,
) -> Result<BTreeSet<u64>> {
    let mut stmt = db.prepare(&format!(
        "SELECT schema_version FROM {}.SCHEMAS WHERE source=?",
        quote(&registry.database)
    ))?;
    let result = stmt
        .query_map([source], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(result)
}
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
}
