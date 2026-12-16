//! State protocol only. Keep the public history and its relational batch
//! catalogue in the destination transaction. Never reinterpret operation
//! deliveries, or use live rows to reconstruct an absent history.
use super::*;

// Date and time comparisons in SQLite are binary text comparisons. Reject
// noncanonical spellings (including offsets, rounded and leap seconds)
// rather than altering the order or equality of a supplier's revisions.
fn canonical(ty: &str, value: &str) -> bool {
    use chrono::{DateTime, NaiveDate, NaiveTime, Timelike};
    match ty {
        "date" => {
            value.len() == 10
                && NaiveDate::parse_from_str(value, "%Y-%m-%d")
                    .is_ok_and(|d| d.to_string() == value)
        }
        "timestamp" => {
            value.len() == 30
                && DateTime::parse_from_rfc3339(value).is_ok_and(|d| {
                    d.nanosecond() < 1_000_000_000
                        && d.to_utc()
                            .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
                            == value
                })
        }
        "time" => {
            value.len() == 18
                && NaiveTime::parse_from_str(value, "%H:%M:%S%.9f").is_ok_and(|t| {
                    t.nanosecond() < 1_000_000_000 && t.format("%H:%M:%S%.9f").to_string() == value
                })
        }
        _ => false,
    }
}

fn validate_times(db: &Connection, d: &Definition, delivery: &str) -> Result<()> {
    use rusqlite::functions::FunctionFlags;
    let fields = d
        .slots
        .iter()
        .filter(|s| matches!(s.ty.as_str(), "date" | "timestamp" | "time"))
        .map(|s| {
            format!(
                "({0} IS NOT NULL AND NOT _tq_exact_time('{1}',{0}))",
                quote(&s.name),
                s.ty
            )
        })
        .collect::<Vec<_>>();
    if fields.is_empty() {
        return Ok(());
    }
    db.create_scalar_function(
        "_tq_exact_time",
        2,
        FunctionFlags::SQLITE_UTF8
            | FunctionFlags::SQLITE_DETERMINISTIC
            | FunctionFlags::SQLITE_DIRECTONLY,
        |context| {
            let ty = context.get_raw(0).as_str()?;
            Ok(context
                .get_raw(1)
                .as_str()
                .is_ok_and(|value| canonical(ty, value)))
        },
    )?;
    jobs::check(
        db,
        "noncanonical SQLite date or time",
        &format!(
            "SELECT * FROM temp.{delivery} WHERE {}",
            fields.join(" OR ")
        ),
        &d.key,
    )
}

pub(super) fn encoded_formats(
    batch: &HistoryBatch,
    formats: &BTreeMap<u64, HistorySchema>,
) -> Result<String> {
    let mut selected = BTreeMap::new();
    for part in &batch.parts {
        let id = part.schema_version;
        selected.insert(
            id,
            formats.get(&id).ok_or("registry: missing branch format")?,
        );
    }
    Ok(serde_json::to_string(&selected)?)
}

pub(super) fn prepare(
    db: &Connection,
    d: &Definition,
    contract: &HistoryContract,
    bound: &Discovery,
) -> Result<()> {
    let registry = bound
        .history
        .as_ref()
        .ok_or("refresh: missing state manifests")?;
    let [input] = bound.intervals.as_slice() else {
        return Err("refresh: expected one multipart state input".into());
    };
    if input.batches.len() != registry.batches.len() {
        return Err("refresh: missing batch summaries".into());
    }
    let catalogue = table(&d.address.batches());
    if bound.previous.is_none() {
        db.execute_batch(&format!(
            "CREATE TABLE {catalogue}(
                 GENERATION TEXT NOT NULL, BATCH_ID INTEGER NOT NULL,
                 PUBLISHED_AT TEXT NOT NULL, BREAKING INTEGER NOT NULL, KIND TEXT NOT NULL,
                 MANIFEST TEXT NOT NULL, FORMATS TEXT NOT NULL,
                 PRIMARY KEY(GENERATION,BATCH_ID)
             ) STRICT;"
        ))?;
    }
    for (batch, summary) in registry.batches.iter().zip(&input.batches) {
        let kind = match batch.kind {
            BatchKind::Snapshot => "snapshot",
            BatchKind::Delta => "delta",
        };
        db.execute(
            &format!("INSERT INTO {catalogue} VALUES(?,?,?,?,?,?,?)"),
            params![
                input.to.generation,
                batch.batch_id,
                history::instant(summary)?,
                batch.breaking,
                kind,
                serde_json::to_string(batch)?,
                encoded_formats(batch, &registry.formats)?
            ],
        )?;
    }
    stage(db, d, contract, registry, &input.to.generation)
}

pub(super) fn roles<'a>(
    d: &'a Definition,
    contract: &'a HistoryContract,
) -> Result<BTreeMap<&'a String, &'a String>> {
    // All copies of a structural role use the same physical input.
    let mut roles = BTreeMap::new();
    for role in contract.key.iter().chain([
        &contract.revision,
        &contract.version,
        &contract.generation,
        &contract.batch_id,
    ]) {
        let slot = d
            .slots
            .iter()
            .find(|s| s.name == *role)
            .ok_or("refresh: missing history role")?;
        roles.insert(&slot.formula, role);
    }
    Ok(roles)
}

// Interpret old states using exactly the same slot and structural role
// mapping as a newly staged multipart delivery.
pub(super) fn projection(
    d: &Definition,
    contract: &HistoryContract,
    schema: &HistorySchema,
    generation: &str,
    batch: &str,
    version: &str,
    read: impl Fn(&str) -> String,
) -> Result<String> {
    let roles = roles(d, contract)?;
    Ok(d.slots
        .iter()
        .map(|slot| {
            let name = roles.get(&slot.formula).copied().unwrap_or(&slot.name);
            if name == &contract.generation {
                generation.into()
            } else if name == &contract.batch_id {
                batch.into()
            } else if name == &contract.version {
                version.into()
            } else if name == &contract.revision {
                read(name)
            } else if let Some(column) = schema.columns.get(name) {
                read(column)
            } else {
                // Only fields outside the branch have no mapping.
                "NULL".into()
            }
        })
        .collect::<Vec<_>>()
        .join(", "))
}

pub(super) fn stage(
    db: &Connection,
    d: &Definition,
    contract: &HistoryContract,
    registry: &HistoryRegistry,
    generation: &str,
) -> Result<()> {
    let columns = slots(d, quote);
    for batch in &registry.batches {
        // Use an untyped staging table. UNION views can borrow affinity
        // from an arbitrary arm and turn an exact integer into a REAL.
        // Keep duplicates and every revision until the compiler checks them.
        let delivery = quote(&Stage::Delivery(batch.batch_id).name());
        db.execute(
            &format!("CREATE TEMP TABLE {delivery} (_batch_id, {columns})"),
            [],
        )?;
        for part in &batch.parts {
            let schema = registry
                .formats
                .get(&part.schema_version)
                .ok_or("registry: missing branch format")?;
            d.validate_history_schema(schema, SchemaProfile::Sqlite)
                .map_err(|why| format!("registry: {why}"))?;
            let fields = projection(d, contract, schema, "?2", "?1", "?3", |name| {
                format!("r.{}", quote(name))
            })?;
            let version = (part.version != 0).then_some(part.version);
            let inserted = db.execute(
                &format!(
                    "INSERT INTO temp.{delivery}
                     SELECT r._batch_id, {fields} FROM {} r WHERE r._batch_id=?1",
                    table(&schema.address)
                ),
                params![batch.batch_id, generation, version],
            )?;
            if inserted as u64 != part.rows {
                return Err("stale: state delivery size changed".into());
            }
        }
        validate_times(db, d, &delivery)?;
        let index = quote(&format!("_tq_states_{}", batch.batch_id));
        db.execute(
            &format!(
                "CREATE INDEX temp.{index} ON {delivery} ({})",
                keys(d, quote, ", ")
            ),
            [],
        )?;
    }
    Ok(())
}

/// A state patch must contain exactly the new observations in its delivery,
/// including the original batch reference. The adapter can check this even
/// on an occupied target where a zero insert count is otherwise plausible.
/// The compiler has already checked conflicts with previously seen states.
pub(super) fn check_patch(db: &Connection, d: &Definition, batch: u64) -> Result<()> {
    let delivery = quote(&Stage::Delivery(batch).name());
    let seen = keys(d, |k| format!("r.{0} IS old.{0}", quote(k)), " AND ");
    let staged = key_match(d, "r", "p");
    let fields = |prefix| {
        slots(d, |s| {
            let field = quote(&format!("{prefix}{s}"));
            format!("{field},typeof({field})")
        })
    };
    // Both lookups use the physical key. Earlier batches in this run have
    // been added to the temporary delta only. EXCEPT removes exact repeats.
    let differs: bool = db.query_row(
        &format!(
            "WITH expected AS MATERIALIZED (
            SELECT {} FROM temp.{delivery} r
            WHERE NOT EXISTS (SELECT 1 FROM {} old WHERE {seen})
              AND NOT EXISTS (SELECT 1 FROM temp._tq_delta p WHERE {staged})
         ), actual AS MATERIALIZED (SELECT {} FROM temp._tq_stage)
         SELECT EXISTS(SELECT * FROM expected EXCEPT SELECT * FROM actual)
             OR EXISTS(SELECT * FROM actual EXCEPT SELECT * FROM expected)",
            fields(""),
            table(&d.address),
            fields("new_")
        ),
        [],
        |r| r.get(0),
    )?;
    if differs {
        return Err(format!("refresh: incomplete or altered state patch for batch {batch}").into());
    }
    Ok(())
}

// The receipt binds the inputs and their schema decisions. Seal the actual
// typed result too. A missing Deleted row, modified archived manifest or
// changed first batch must fail even when the row count is identical.
fn digest(db: &Connection, receipt: &RefreshReceipt) -> Result<String> {
    let d = &receipt.definition;
    discovery::stored_columns(db, d)?;
    let schema = quote(&d.address.database);
    let journal = Address {
        database: d.address.database.clone(),
        table: format!("{}_CHANGES", d.address.table),
    };
    let state = discovery::table_fingerprint(db, &d.address)?;
    let changes = discovery::table_fingerprint(db, &journal)?;
    let catalogue = discovery::table_fingerprint(db, &d.address.batches())?;
    let (batches, publications): (String, String) = db.query_row(
        &format!(
            "SELECT (SELECT _tq_row_hashes(_tq_row_hash(generation, batch_id, batch)
                       ORDER BY generation,batch_id) FROM {schema}._tq_batches WHERE target=?1),
                    (SELECT _tq_row_hashes(_tq_row_hash(generation, version, receipt, logical_rows, breaking)
                       ORDER BY generation,version) FROM {schema}._tq_publications WHERE target=?1)"
        ),
        [&d.target],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(fingerprint(&(
        receipt,
        state,
        changes,
        catalogue,
        batches,
        publications,
    )))
}

pub(super) fn verify(db: &Connection, receipt: &RefreshReceipt) -> Result<()> {
    let d = &receipt.definition;
    if d.history.is_none() {
        return Ok(());
    }
    let lost = "refresh: missing or modified history, journal or batch evidence";
    let schema = quote(&d.address.database);
    let stored: Option<String> = db
        .query_row(
            &format!("SELECT digest FROM {schema}._tq_state_evidence WHERE target=? AND plan_id=?"),
            params![d.target, receipt.plan_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| lost)?;
    if stored.ok_or(lost)? != digest(db, receipt).map_err(|_| lost)? {
        return Err(lost.into());
    }
    Ok(())
}

pub(super) fn save(db: &Connection, receipt: &RefreshReceipt) -> Result<()> {
    let d = &receipt.definition;
    let schema = quote(&d.address.database);
    db.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS {schema}._tq_state_evidence(
            target TEXT PRIMARY KEY, plan_id TEXT NOT NULL, digest TEXT NOT NULL
         ) STRICT;"
    ))?;
    let digest = digest(db, receipt)?;
    db.execute(
        &format!(
            "INSERT INTO {schema}._tq_state_evidence VALUES(?,?,?)
             ON CONFLICT(target) DO UPDATE SET plan_id=excluded.plan_id,digest=excluded.digest"
        ),
        params![d.target, receipt.plan_id, digest],
    )?;
    Ok(())
}

#[test]
fn typed_temporal_values_keep_exact_binary_order() {
    assert!(canonical("date", "2024-02-29"));
    assert!(!canonical("date", "2023-02-29"));
    assert!(canonical("timestamp", "2026-03-01T22:15:00.000000001Z"));
    assert!(!canonical("timestamp", "2026-03-01T22:15:00.1Z"));
    assert!(!canonical("timestamp", "2026-03-01T22:15:60.000000000Z"));
    assert!(canonical("time", "23:59:59.999999999"));
    assert!(!canonical("time", "23:59:60.000000000"));
}
