//! Independent SQLite producer of history deliveries, used in examples and
//! tests. Every history has one input table with a JSON document. The views
//! `<TABLE>_V<n>` and `<TABLE>_DELETED` let a test write and an oracle read
//! one version as typed columns. The CLI sees only the table and BATCHES.
use rusqlite::{params, Connection};

/// (column of the view, its SQLite type, name in the document).
pub type Field<'a> = (&'a str, &'a str, &'a str);

const ID: &[(&str, &str)] = &[("id", "INTEGER")];

pub fn registry(db: &Connection) {
    db.execute_batch(
        "CREATE TABLE BATCHES(source TEXT NOT NULL, batch_id INTEGER NOT NULL,
            breaking INTEGER NOT NULL, published_at TEXT NOT NULL, rows INTEGER NOT NULL,
            PRIMARY KEY(source,batch_id));
         CREATE TABLE _TQ_DRAFTS AS SELECT * FROM BATCHES WHERE 0;
         CREATE UNIQUE INDEX draft_key ON _TQ_DRAFTS(source,batch_id);",
    )
    .unwrap();
}

/// The input table and the view that writes its deletions.
pub fn input(db: &Connection, table: &str, keys: &[(&str, &str)]) {
    let columns: String = keys
        .iter()
        .map(|(name, ty)| format!("{name} {ty} NOT NULL, "))
        .collect();
    let index: String = keys.iter().map(|(name, _)| format!("{name},")).collect();
    db.execute_batch(&format!(
        "CREATE TABLE {table}(_batch_id INTEGER NOT NULL, {columns}
            revision INTEGER NOT NULL, version INTEGER NOT NULL, params JSON);
         CREATE INDEX revisions_{table} ON {table}({index}revision);"
    ))
    .unwrap();
    view(db, table, &format!("{table}_DELETED"), -1, keys, &[]);
}

/// The view that writes the documents of one live version.
pub fn format(db: &Connection, table: &str, version: i64, keys: &[(&str, &str)], fields: &[Field]) {
    view(
        db,
        table,
        &format!("{table}_V{version}"),
        version,
        keys,
        fields,
    );
}

/// Without an explicit revision the view assigns the next one of this key.
fn view(
    db: &Connection,
    table: &str,
    name: &str,
    version: i64,
    keys: &[(&str, &str)],
    fields: &[Field],
) {
    let mut columns = vec!["_batch_id".to_owned()];
    columns.extend(keys.iter().map(|(name, _)| (*name).to_owned()));
    columns.push("revision".into());
    let read: String = fields
        .iter()
        .map(|(column, ty, field)| {
            format!(", CAST(json_extract(params,'$.{field}') AS {ty}) AS {column}")
        })
        .collect();
    let same: String = keys
        .iter()
        .map(|(name, _)| format!(" AND {name}=NEW.{name}"))
        .collect();
    let mut values: Vec<_> = columns.iter().map(|name| format!("NEW.{name}")).collect();
    *values.last_mut().unwrap() = format!(
        "coalesce(NEW.revision,(SELECT 1+coalesce(max(revision),0) FROM {table} WHERE 1{same}))"
    );
    let document = if version < 0 {
        "NULL".to_owned()
    } else {
        let pairs: Vec<_> = fields
            .iter()
            .map(|(column, _, field)| format!("'{field}',NEW.{column}"))
            .collect();
        format!("json_object({})", pairs.join(","))
    };
    db.execute_batch(&format!(
        "DROP VIEW IF EXISTS {name};
         CREATE VIEW {name} AS SELECT {}{read} FROM {table} WHERE version={version};
         CREATE TRIGGER write_{name} INSTEAD OF INSERT ON {name} BEGIN
            INSERT INTO {table} VALUES({},{version},{document});
         END;",
        columns.join(","),
        values.join(",")
    ))
    .unwrap();
}

/// A history whose key is one integer.
pub fn family(db: &Connection, table: &str, formats: &[(i64, &[Field])]) {
    input(db, table, ID);
    for (version, fields) in formats {
        format(db, table, *version, ID, fields);
    }
}

pub const DEAL: &[Field] = &[
    ("BUYER_ID", "INTEGER", "buyer"),
    ("AMOUNT", "REAL", "amount"),
    ("STATUS", "TEXT", "status"),
];

/// The input of the documented model.
pub fn schema(db: &Connection) {
    registry(db);
    family(db, "USERS", &[(1, &[("NAME", "TEXT", "name")])]);
    for table in ["DEALS", "RESTARTED"] {
        family(db, table, &[(1, DEAL), (2, DEAL)]);
    }
}

/// Announce a complete delivery. Its rows must already be in the input table.
pub fn manifest(db: &Connection, source: &str, batch: i64, breaking: bool) {
    db.execute(
        &format!(
            "INSERT INTO _TQ_DRAFTS SELECT ?,?,?,?,count(*) FROM {source} WHERE _batch_id=?2"
        ),
        params![
            format!("raw.{source}"),
            batch,
            breaking,
            format!("2026-01-02T03:04:05.{batch:09}Z"),
        ],
    )
    .unwrap();
}
