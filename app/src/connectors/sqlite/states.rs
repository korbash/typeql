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

// Use the history's (key..., revision) index for the correlated maximum.
// Value indexes accelerate equality probes without storing a second
// population. A tombstone still wins over a late live row.
fn prepare_inverse(db: &Connection, plan: &RefreshPlan, h: &HistoryContract) -> Result<()> {
    let fields = plan.current_fields();
    if fields.is_empty() || plan.action == Action::Verify {
        return Ok(());
    }
    let a = &plan.definition.address;
    for slot in fields.iter().filter(|s| s.name != h.version) {
        let name = quote(&format!("_tq_owner_{}", fingerprint(&(a, &slot.name))));
        db.execute(
            &format!(
                "CREATE INDEX IF NOT EXISTS {}.{name} ON {} ({})",
                quote(&a.database),
                quote(&a.table),
                quote(&slot.name)
            ),
            [],
        )?;
    }
    let latest = quote(&Stage::Latest(a).name());
    let history = table(a);
    let same_key = h
        .key
        .iter()
        .map(|name| {
            let column = quote(name);
            format!("p.{column} = r.{column}")
        })
        .collect::<Vec<_>>()
        .join(" AND ");
    // Unit has a single global maximum, including tombstones.
    let predicate = if same_key.is_empty() {
        String::new()
    } else {
        format!(" WHERE {same_key}")
    };
    let rev = quote(&h.revision);
    db.execute_batch(&format!(
        "CREATE TEMP VIEW {latest} AS SELECT r.* FROM {history} r
         WHERE r.{rev} = (SELECT MAX(p.{rev}) FROM {history} p{predicate})"
    ))?;
    Ok(())
}

pub(super) fn prepare(
    db: &Connection,
    plan: &RefreshPlan,
    contract: &HistoryContract,
    bound: &Discovery,
) -> Result<()> {
    let d = &plan.definition;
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
    prepare_inverse(db, plan, contract)?;
    let catalogue = table(&d.address.batches());
    if bound.previous.is_none() {
        db.execute_batch(&format!(
            "CREATE TABLE {catalogue}(
                 GENERATION TEXT NOT NULL, BATCH_ID INTEGER NOT NULL,
                 PUBLISHED_AT TEXT NOT NULL, BREAKING INTEGER NOT NULL,
                 ROWS INTEGER NOT NULL, CONTENT_HASH TEXT NOT NULL,
                 PRIMARY KEY(GENERATION,BATCH_ID)
             ) STRICT;"
        ))?;
    }
    for (batch, summary) in registry.batches.iter().zip(&input.batches) {
        db.execute(
            &format!("INSERT INTO {catalogue} VALUES(?,?,?,?,?,?)"),
            params![
                input.to.generation,
                batch.batch_id,
                instant(summary)?,
                batch.breaking,
                summary.rows,
                batch.content_hash()?
            ],
        )?;
    }
    stage(db, d, contract, registry, &input.to.generation)
}

pub(super) fn projection(
    d: &Definition,
    contract: &HistoryContract,
    schema: &HistorySchema,
    generation: &str,
    batch: &str,
    version: &str,
    read: impl Fn(&str) -> String,
) -> Result<String> {
    Ok(contract.project(&d.slots, schema, generation, batch, version, read)?)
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

/// Full audit belongs to release verification and input transfer. Compare each
/// recorded delivery with its protected receipt and its append-only journal.
pub(super) fn verify(db: &Connection, receipt: &RefreshReceipt) -> Result<()> {
    let d = &receipt.definition;
    let Some(h) = &d.history else { return Ok(()) };
    let lost = "refresh: missing or modified history, journal or batch evidence";
    let schema = quote(&d.address.database);
    let state = table(&d.address);
    let catalogue = table(&d.address.batches());
    let mut query = db.prepare(&format!(
        "SELECT receipt FROM {schema}._tq_publications WHERE target=?"
    ))?;
    let mut count = 0u64;
    let mut generations = BTreeMap::new();
    for saved in query.query_map([&d.target], |r| r.get::<_, String>(0))? {
        let r: RefreshReceipt = serde_json::from_str(&saved?)?;
        storage::check_publication(db, &r)?;
        let run: String = db.query_row(
            &format!("SELECT plan FROM {schema}._tq_runs WHERE plan_id=?"),
            [&r.plan_id],
            |row| row.get(0),
        )?;
        let plan: RefreshPlan = serde_json::from_str(&run)?;
        let bound = plan.request.discovery.ok_or(lost)?;
        let registry = bound.history.ok_or(lost)?;
        let [position] = r.positions.as_slice() else {
            return Err(lost.into());
        };
        for (batch, summary) in registry.batches.iter().zip(&bound.intervals[0].batches) {
            let ok:bool=db.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM {catalogue} WHERE GENERATION=? AND BATCH_ID=? AND PUBLISHED_AT=? AND BREAKING=? AND ROWS=? AND CONTENT_HASH=?)"),
                params![position.generation,batch.batch_id, instant(summary)?,batch.breaking,summary.rows,batch.content_hash()?],
                |row|row.get(0))?;
            if !ok {
                return Err(lost.into());
            }
            count += 1;
        }
        generations
            .entry(r.publication.generation.clone())
            .or_insert_with(|| (r.definition.clone(), position.generation.clone()));
    }
    if db.query_row(&format!("SELECT count(*) FROM {catalogue}"), [], |r| {
        r.get::<_, u64>(0)
    })? != count
    {
        return Err(lost.into());
    }
    let mut seen = 0u64;
    for (generation, (before, source)) in generations {
        let log = if generation == receipt.publication.generation {
            journal(d)
        } else {
            format!(
                "{schema}.{}",
                quote(&format!("_tq_archive_{generation}_changes"))
            )
        };
        let equal = before
            .slots
            .iter()
            .map(|s| {
                format!(
                    "t.{} IS j.{}",
                    quote(&s.name),
                    quote(&format!("new_{}", s.name))
                )
            })
            .collect::<Vec<_>>()
            .join(" AND ");
        let pair = key_match(&before, "t", "j");
        let (rows, missing): (u64, u64) = db.query_row(
            &format!(
                "SELECT count(*),count(*) FILTER(WHERE t.{} IS NULL OR NOT ({equal}))
                 FROM {log} j LEFT JOIN {state} t ON {pair} AND t.{}=?",
                quote(&h.revision),
                quote(&h.generation)
            ),
            [source],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if missing != 0 {
            return Err(lost.into());
        }
        seen += rows;
    }
    if seen != receipt.counters.rows_after {
        return Err(lost.into());
    }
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

pub(super) fn instant(batch: &Batch) -> Result<String> {
    use chrono::Datelike;
    let nanos = batch.published_at_nanos;
    let time = i64::try_from(batch.published_at)
        .ok()
        .and_then(|secs| chrono::DateTime::from_timestamp(secs, nanos))
        .filter(|t| t.year() <= 9999 && nanos < 1_000_000_000)
        .ok_or("registry: published_at outside tq.Time")?;
    Ok(time.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true))
}

#[test]
fn utc_storage_orders_nanoseconds_without_truncating_the_registry() -> Result<()> {
    fn batch(batch_id: u64, published_at: u64, nanos: u32) -> Batch {
        Batch {
            batch_id,
            breaking: false,
            rows: 1,
            published_at,
            published_at_nanos: nanos,
            fingerprint: "rows".into(),
        }
    }

    let at = |nanos| instant(&batch(1, 1, nanos));
    assert_eq!(at(0)?, "1970-01-01T00:00:01.000000000Z");
    assert_eq!(at(1)?, "1970-01-01T00:00:01.000000001Z");
    assert!(at(0)? < at(1)?);
    assert!(at(100_000_000)? < at(110_000_000)?);
    assert!(at(1_000_000_000).is_err());
    assert!(instant(&batch(1, 253_402_300_800, 0)).is_err());
    Ok(())
}
