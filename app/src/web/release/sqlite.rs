//! Read-only SQLite fixture. Hold one connection to the retained files across
//! compilation and execution, without keeping the active pointer locked.
use super::{ApiError, ApiResult, Pin, ReadManifest, SchemaProfile};
use rusqlite::{types::ValueRef, Connection, OpenFlags};
use serde_json::{json, Value};
use std::{path::Path, time::Instant};
use tokio_util::sync::CancellationToken;
use typeql_protocol::{read_manifest::FETCH_SQLITE, refresh::AccessScope};

fn unavailable(_: rusqlite::Error) -> ApiError {
    ApiError::new(503, "SQLite release or retained generation unavailable")
}

fn attach(db: &Connection, file: &Path, alias: &str) -> ApiResult<()> {
    let mut uri = reqwest::Url::from_file_path(file)
        .map_err(|_| ApiError::new(503, "Invalid SQLite path"))?;
    uri.set_query(Some("mode=ro"));
    db.execute("ATTACH DATABASE ?1 AS ?2", [uri.as_str(), alias])
        .map_err(unavailable)?;
    Ok(())
}

pub(super) fn pin(path: &Path, scope: &AccessScope, raw: Option<&Path>) -> ApiResult<Pin> {
    let meta =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(unavailable)?;
    let wanted = serde_json::to_string(scope).map_err(ApiError::internal)?;
    let (release, data, installation, id): (String, String, String, String) = meta
        .query_one(FETCH_SQLITE, [wanted.as_str(), "sqlite"], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .map_err(unavailable)?;
    let manifest: ReadManifest = serde_json::from_str(&data)
        .map_err(|_| ApiError::new(503, "Invalid release manifest; check SDK compatibility"))?;
    manifest
        .validate(scope, SchemaProfile::Sqlite, typeql_core::ENGINE_HASH, "")
        .map_err(|error| ApiError::new(503, error))?;
    if manifest.release != release {
        return Err(ApiError::new(503, "Active pointer does not match manifest"));
    }
    let db = Connection::open_in_memory().map_err(unavailable)?;
    db.execute_batch("PRAGMA trusted_schema = OFF; PRAGMA query_only = ON;")
        .map_err(unavailable)?;
    let generation = format!("tq_release_{id}");
    let managed = || manifest.bindings.iter().filter(|b| b.managed);
    if installation.is_empty()
        || !super::super::matches(r"^[0-9a-f]{32}$", &id)
        || managed()
            .any(|b| b.physical.database != generation || b.physical.table != b.address.table)
    {
        return Err(ApiError::new(
            503,
            "SQLite writer generation does not match manifest",
        ));
    }
    if managed().next().is_some() {
        let file = path.with_file_name(format!("{generation}.sqlite"));
        attach(&db, &file, &generation)?;
        // A report-only release may reuse a previous generation. Compare
        // the file's identity with the pinned address, not the active ID.
        db.query_one(
            &format!(
                "SELECT 1 FROM \"{generation}\"._tq_server_generation
                WHERE singleton=1 AND installation=?1 AND release=?2"
            ),
            [installation.as_str(), id.as_str()],
            |_| Ok(()),
        )
        .map_err(|_| ApiError::new(503, "SQLite generation identity mismatch"))?;
    }
    if let Some(raw) = raw {
        if manifest
            .bindings
            .iter()
            .any(|b| !b.managed && b.address.database.eq_ignore_ascii_case("raw"))
        {
            attach(&db, raw, "raw")?;
            let internal = db
                .query_one(
                    "SELECT EXISTS(SELECT 1 FROM raw.sqlite_schema
                     WHERE name COLLATE NOCASE IN ('_tq_server_generation', 'tq_server_state'))",
                    [],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(unavailable)?;
            if internal {
                return Err(ApiError::new(
                    503,
                    "A server database cannot be used as an external SQLite input",
                ));
            }
        }
    }
    Ok(Pin {
        manifest,
        sqlite: Some(db),
    })
}

pub(in crate::web) async fn execute(
    db: Connection,
    preview: Value,
    parameters: Value,
    limit: usize,
    cancel: CancellationToken,
) -> ApiResult<Value> {
    if preview["dialect"] != "sqlite"
        || !super::super::query::select(preview["sql"].as_str().unwrap_or(""))
    {
        return Err(ApiError::new(422, "Expected SQLite SELECT"));
    }
    let interrupt = db.get_interrupt_handle();
    let mut execution = tokio::task::spawn_blocking(move || {
        let started = Instant::now();
        let sql = preview["sql"].as_str().unwrap();
        let mut statement = db.prepare(sql).map_err(unavailable)?;
        if !statement.readonly() {
            return Err(ApiError::new(422, "Expected read-only query"));
        }
        let mut columns = statement
            .column_names()
            .into_iter()
            .map(|name| json!({"name":name,"displayName":name,"type":"type/*"}))
            .collect::<Vec<_>>();
        for i in 1..=statement.parameter_count() {
            let name = statement
                .parameter_name(i)
                .and_then(|n| n.strip_prefix(':'))
                .ok_or_else(|| ApiError::new(400, "Unknown SQLite parameter"))?;
            let parameter = preview["parameters"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|p| p["name"] == name)
                .ok_or_else(|| ApiError::new(400, "Unknown SQLite parameter"))?;
            let value = super::super::query::sqlite_parameter(parameter, &parameters[name])?;
            statement
                .raw_bind_parameter(i, value)
                .map_err(unavailable)?;
        }
        // SQLite values can change storage class between rows. NULL carries no type evidence.
        let mut kinds = vec![None; columns.len()];
        let mut rows = Vec::new();
        let mut cursor = statement.raw_query();
        let mut truncated = false;
        while let Some(row) = cursor.next().map_err(unavailable)? {
            if rows.len() == limit {
                truncated = true;
                break;
            }
            let mut cells = Vec::new();
            for (index, kind) in kinds.iter_mut().enumerate() {
                let (cell, observed) = match row.get_ref(index).map_err(unavailable)? {
                    ValueRef::Null => {
                        cells.push(Value::Null);
                        continue;
                    }
                    ValueRef::Integer(i) => (super::super::integer_cell(i), "type/Integer"),
                    ValueRef::Real(f) if f.is_finite() => (Value::from(f), "type/Float"),
                    ValueRef::Text(s) => (
                        Value::from(std::str::from_utf8(s).map_err(ApiError::internal)?),
                        "type/Text",
                    ),
                    _ => return Err(ApiError::new(422, "Unsupported SQLite value")),
                };
                *kind = Some(match *kind {
                    None => observed,
                    Some(previous) if previous == observed => observed,
                    Some("type/Integer" | "type/Float") if observed != "type/Text" => "type/Float",
                    _ => "type/*",
                });
                cells.push(cell);
            }
            rows.push(cells);
        }
        for (column, kind) in columns.iter_mut().zip(kinds) {
            column["type"] = json!(kind.unwrap_or("type/*"));
        }
        Ok(
            json!({"columns": columns, "rows":rows, "rowCount":rows.len(), "truncated": truncated,
            "elapsedMs":started.elapsed().as_millis() as u64, "database":"sqlite","executedSql":sql}),
        )
    });
    tokio::select! {
        result = &mut execution => result.map_err(ApiError::internal)?,
        _ = cancel.cancelled() => {
            interrupt.interrupt();
            let _ = execution.await;
            Err(ApiError::new(499,"Запрос отменён"))
        }
    }
}
