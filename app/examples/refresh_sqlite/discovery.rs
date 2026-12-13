//! Read the registry and its complete append-only input inside the caller's
//! transaction. Never infer publication from the last row in the raw table.
use super::*;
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

pub(super) fn schema(db: &Connection, address: &Address) -> Result<Schema> {
    let mut query =
        db.prepare("SELECT name, type, hidden FROM pragma_table_xinfo(?1, ?2) ORDER BY cid")?;
    let mut rows = query.query([&address.table, &address.database])?;
    let mut schema = Vec::new();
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
        schema.push((name, row.get(1)?));
    }
    if schema.is_empty() {
        return Err("registry: missing input table".into());
    }
    Ok(schema)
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

fn validate_schema(def: &Definition, raw: &Schema, registry: &Schema) -> Result<String> {
    let fields = [
        "source",
        "batch_id",
        "kind",
        "breaking",
        "rows",
        "published_at",
    ];
    if names(registry) != fields.map(String::from).into() {
        return Err("registry: invalid BATCHES schema".into());
    }
    let mut expected = BTreeSet::from(["_batch_id", "_seq", "_op"].map(String::from));
    for slot in &def.slots {
        let name = slot.name.to_ascii_lowercase();
        if matches!(name.as_str(), "_updated_at" | "updated_at") || !expected.insert(name) {
            return Err("registry: reserved or duplicate SQLite column".into());
        }
    }
    let mut actual = names(raw);
    actual.remove("_updated_at");
    if expected != actual {
        return Err("registry: raw columns do not match the definition".into());
    }
    let mut keys = BTreeSet::new();
    let mut invalid = String::new();
    for key in &def.key {
        let slot = def
            .slots
            .iter()
            .find(|s| &s.name == key)
            .ok_or("registry: unknown key column")?;
        if !keys.insert(key) {
            return Err("registry: duplicate key column".into());
        }
        if def.key.len() == 1 || !slot.nullable {
            invalid.push_str(&format!(" OR r.{} IS NULL", quote(key)));
        }
    }
    Ok(invalid)
}

fn timestamp(value: ValueRef<'_>) -> Result<u64> {
    match value {
        ValueRef::Integer(t) if t >= 0 => Ok(t as u64),
        ValueRef::Text(raw) => std::str::from_utf8(raw)
            .ok()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .and_then(|dt| u64::try_from(dt.timestamp()).ok())
            .ok_or_else(|| "registry: invalid published_at timestamp".into()),
        _ => Err("registry: invalid published_at timestamp".into()),
    }
}

pub(super) struct Window {
    pub after: u64,
    pub through: u64,
    pub recheck: bool,
}

pub(super) struct Prefix {
    pub through: u64,
    pub published_at: u64,
    pub batches: Vec<Batch>,
    pub available_through: Option<u64>,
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
    let columns = schema(db, input)?;
    let invalid_key = validate_schema(definition, &columns, &schema(db, registry)?)?;
    register_hashes(db)?;

    // Join to the registry before inspecting operations: even malformed rows
    // are invisible until publication. Keep the left side for empty snapshots.
    // Count contiguous registry numbers beyond the selected prefix on initial
    // discovery only. Neither read nor attest operations in that tail.
    let mut query = db.prepare(&format!(
        "WITH published AS (
           SELECT * FROM {} WHERE source COLLATE NOCASE = ?1
             AND (?2 IS NULL OR batch_id <= ?2)
         ), operations AS (
           SELECT r._batch_id AS id, count(*) AS n,
                  count(DISTINCT CASE WHEN typeof(r._seq) = 'integer'
                       AND r._seq BETWEEN 1 AND p.rows THEN r._seq END) AS valid_seq,
                  count(*) FILTER (WHERE typeof(r._batch_id) != 'integer'
                       OR (r._op IS NOT 'update' AND (r._op IS NOT 'delete' OR p.kind = 'snapshot'))
                       {invalid_key}) AS invalid,
                  _tq_row_hashes(_tq_row_hash({}) ORDER BY r._seq) AS digest
           FROM {} AS r JOIN published AS p ON r._batch_id = p.batch_id
           WHERE p.batch_id <= ?3
           GROUP BY r._batch_id
         )
         SELECT p.source, p.batch_id, p.kind, p.breaking, p.rows, p.published_at,
                CASE WHEN p.batch_id <= ?3 THEN
                    _tq_row_hash(p.source, p.batch_id, p.kind, p.breaking, p.rows, p.published_at) END,
                coalesce(o.n, 0), coalesce(o.valid_seq, 0), coalesce(o.invalid, 0), o.digest
         FROM published AS p LEFT JOIN operations AS o ON p.batch_id = o.id
         ORDER BY p.batch_id",
        table(registry),
        row_columns(&columns),
        table(input)
    ))?;
    let mut rows = query.query(params![
        source,
        window.recheck.then_some(window.through),
        window.through
    ])?;
    let mut seen = 0_u64;
    let mut last = None;
    let mut batches = Vec::new();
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
        let batch = Batch {
            batch_id: batch_id as u64,
            kind,
            breaking,
            rows: count as u64,
            published_at: timestamp(row.get_ref(5)?)?,
            fingerprint: fingerprint(&(&columns, header, digest)),
        };
        match accepted.next().transpose()? {
            Some(original) if original != batch => {
                return Err(
                    format!("registry: replay fingerprint mismatch at batch {batch_id}").into(),
                );
            }
            None if seen <= window.after => {
                return Err("refresh: accepted batch history unavailable".into())
            }
            _ => (),
        }
        last = Some((batch.batch_id, batch.published_at));
        if seen > window.after {
            batches.push(batch);
        }
    }
    if seen < window.after || accepted.next().transpose()?.is_some() {
        return Err("registry: previously accepted history is missing".into());
    }
    let (through, published_at) = last.ok_or("registry: no published initial snapshot")?;
    Ok(Prefix {
        through,
        published_at,
        batches,
        available_through: (seen > through).then_some(seen),
    })
}

#[cfg(test)]
mod tests {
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
        Ok(super::discover(
            db,
            registry,
            definition,
            &mut accepted.iter().cloned().map(Ok),
            window,
        )?
        .batches)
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
