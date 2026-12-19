//! Independent SQLite producer for the multipart protocol used in examples
//! and tests. The CLI discovers the batches through the registries.
#[path = "../../src/connectors/sqlite/history_hash.rs"]
mod history_hash;
use rusqlite::{params, Connection};

fn table(source: &str, version: i64) -> String {
    if version == 0 {
        format!("{source}_DELETED")
    } else {
        format!("{source}_V{version}")
    }
}

pub fn registry(db: &Connection) {
    db.execute_batch(
        "CREATE TABLE SCHEMAS(source TEXT, schema_version INTEGER, version INTEGER,
            input_table TEXT, layout TEXT, columns TEXT, PRIMARY KEY(source,schema_version));
         CREATE TABLE BATCHES(source TEXT, batch_id INTEGER, breaking INTEGER, published_at TEXT,
            rows INTEGER, content_hash TEXT, PRIMARY KEY(source,batch_id));
CREATE TABLE _TQ_DRAFTS AS SELECT * FROM BATCHES WHERE 0;
CREATE UNIQUE INDEX draft_key ON _TQ_DRAFTS(source,batch_id);",
    )
    .unwrap();
}

pub fn schema(db: &Connection) {
    registry(db);
    for source in ["USERS", "DEALS", "RESTARTED"] {
        let versions = if source == "USERS" { 0..=1 } else { 0..=2 };
        for version in versions {
            let name = table(source, version);
            let fields = match (source, version) {
                (_, 0) => "",
                ("USERS", _) => ", NAME TEXT NOT NULL",
                _ => ", BUYER_ID INTEGER NOT NULL, AMOUNT REAL, STATUS TEXT NOT NULL",
            };
            db.execute_batch(&format!(
                "CREATE TABLE {name}(_batch_id INTEGER NOT NULL, id INTEGER NOT NULL,
                    revision INTEGER NOT NULL{fields})"
            ))
            .unwrap();
            db.execute(
                r#"INSERT INTO SCHEMAS
                 SELECT ?1, ?2, ?3, ?4,
                    json_group_object(name, json_object('type', type, 'nullable',
                        json(CASE WHEN "notnull" THEN 'false' ELSE 'true' END))),
                    json_group_object(name, name) FILTER (WHERE name NOT IN ('revision','_batch_id'))
                 FROM pragma_table_info(?4)"#,
                params![format!("raw.{source}"), 10 + version, version, name],
            )
            .unwrap();
        }
    }
}

// The example producer sorts row digests in memory. The consumer performs
// the same sort inside SQLite without transferring the delivery to Rust.
fn content(db: &Connection, name: &str, batch: i64) -> (usize, String) {
    let schema = db
        .prepare("SELECT name,type FROM pragma_table_info(?) ORDER BY name")
        .unwrap()
        .query_map([name], |r| {
            let column: String = r.get(0)?;
            let ty: String = r.get(1)?;
            Ok((column, history_hash::affinity_tag(&ty)))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    let (columns, tags): (Vec<_>, String) = schema.into_iter().unzip();
    let mut statement = db
        .prepare(&format!(
            "SELECT {} FROM {name} WHERE _batch_id=?",
            columns.join(",")
        ))
        .unwrap();
    let mut hashes = statement
        .query_map([batch], |row| {
            let values = (0..columns.len()).map(|i| row.get_ref_unwrap(i));
            Ok(history_hash::row(&tags, values))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    hashes.sort_unstable();
    let mut part = history_hash::Part::default();
    for digest in &hashes {
        part.push(digest);
    }
    (hashes.len(), part.digest())
}

pub fn manifest(db: &Connection, source: &str, batch: i64, breaking: bool, parts: &[i64]) {
    let tx = db.unchecked_transaction().unwrap();
    use sha2::{Digest, Sha256};
    let mut total = 0;
    let mut hash = Sha256::new();
    let mut schemas = tx
        .prepare("SELECT version, input_table FROM SCHEMAS WHERE source=? ORDER BY schema_version")
        .unwrap();
    let formats = schemas
        .query_map([format!("raw.{source}")], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap();
    for item in formats {
        let (version, name) = item.unwrap();
        if !parts.contains(&version) {
            continue;
        }
        let (count, digest) = content(&tx, &name, batch);
        total += count;
        if count > 0 {
            hash.update(digest);
        }
    }
    drop(schemas);
    tx.execute(
        "INSERT INTO _TQ_DRAFTS VALUES(?,?,?,?,?,?)",
        params![
            format!("raw.{source}"),
            batch,
            breaking,
            format!("2026-01-02T03:04:05.{batch:09}Z"),
            total,
            format!("{:x}", hash.finalize())
        ],
    )
    .unwrap();
    tx.commit().unwrap();
}
