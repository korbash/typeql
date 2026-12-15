//! First receipt belongs to a fact, independently of its current presence.
//! The durable ledger and all delivery views use the same transaction as
//! validation, writes, journal and receipt. No key or observation leaves SQL.
use super::*;
use rusqlite::types::Value;

const LOST: &str = "refresh: missing or modified ingested_at history, restore it before continuing";

fn ledger(d: &Definition, fact: &FactContract, scope: &AccessScope) -> Address {
    let identity = fingerprint(&(scope, &fact.identity));
    Address {
        database: d.address.database.clone(),
        table: format!("_tq_first_seen_{identity}"),
    }
}

// Adding an equivalent physical alias can change which slot carries a
// fact role. In that case the existing correspondence is unchanged.
// A constant role cannot distinguish two rows of the same generation.
fn same_keys(d: &Definition, fact: &FactContract) -> bool {
    if d.key == fact.key {
        return true;
    }
    if d.key.len() != fact.key.len() {
        return false;
    }
    let mut unmatched: Vec<_> = d
        .slots
        .iter()
        .filter(|s| fact.key.contains(&s.name))
        .collect();
    for physical in d.slots.iter().filter(|s| d.key.contains(&s.name)) {
        let Some(i) = unmatched
            .iter()
            .position(|k| d.same_fact_value(physical, k))
        else {
            return false;
        };
        unmatched.swap_remove(i);
    }
    unmatched.is_empty()
}

// The storage key locates a row within one raw generation. Only the proven
// fact key identifies it across generations. Keep the correspondence for
// deleted facts too, but do not transfer a supplier's codes to a new input.
fn pairs(d: &Definition, fact: &FactContract, history: &Address) -> Option<Address> {
    if same_keys(d, fact) {
        return None;
    }
    let generation = fingerprint(&(&history.table, &d.input));
    Some(Address {
        database: history.database.clone(),
        table: format!("_tq_fact_keys_{generation}"),
    })
}

fn fixed_value(role: &FixedFactRole) -> Result<Value> {
    Ok(match &role.value {
        KeyLiteral::Null => Value::Null,
        KeyLiteral::Bool(value) => Value::Integer(i64::from(*value)),
        KeyLiteral::Integer(value) => Value::Integer(*value),
        KeyLiteral::Number(value) => Value::Real(
            value
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or("refresh: invalid numeric fact key role")?,
        ),
        KeyLiteral::Text(value) => Value::Text(value.clone()),
    })
}

fn fact_key(fact: &FactContract, fixed: &str) -> Vec<String> {
    fact.key_roles()
        .map(|role| match role {
            FactKeyRole::Column(name) => format!("r.{}", quote(name)),
            FactKeyRole::Constant(_) => fixed.to_owned(),
        })
        .collect()
}

fn row_key(key: &[String]) -> Vec<String> {
    key.iter()
        .map(|name| format!("r.{}", quote(name)))
        .collect()
}

fn matches(key: &[String], prefix: &str) -> String {
    key.iter()
        .enumerate()
        .map(|(i, k)| format!("h.{prefix}{i} IS {k}"))
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn create(
    db: &Connection,
    fact: &FactContract,
    address: &Address,
    row: Option<&[String]>,
) -> Result<()> {
    let fields = (0..fact.key_roles().len())
        .map(|i| format!("k{i}"))
        .collect::<Vec<_>>();
    let schema = quote(&address.database);
    let name = quote(&address.table);
    let index = uuid::Uuid::new_v4().simple();
    // STRICT ANY preserves the incoming storage classes until *all* checks
    // have passed, including large integer keys carried by Number. Like the
    // state, the ledger matches integer and real numeric equals by identity.
    let layout = |fields: &[String]| {
        fields
            .iter()
            .map(|k| format!("{k} ANY"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let unique = |fields: &[String]| {
        fields
            .iter()
            .map(|k| storage::unique_part(k))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let physical = row.map(|key| (0..key.len()).map(|i| format!("p{i}")).collect::<Vec<_>>());
    let value = physical
        .as_ref()
        .map_or_else(|| "ingested_at TEXT NOT NULL".into(), |key| layout(key));
    db.execute_batch(&format!(
        "CREATE TABLE {schema}.{name} ({value}, {}) STRICT;
         CREATE UNIQUE INDEX {schema}._tq_once_{index} ON {name} ({});
         CREATE INDEX {schema}._tq_find_{index} ON {name} ({});",
        layout(&fields),
        unique(&fields),
        fields.join(", ")
    ))?;
    if let Some(key) = physical {
        db.execute(
            &format!(
                "CREATE UNIQUE INDEX {schema}._tq_row_{index} ON {name} ({})",
                unique(&key)
            ),
            [],
        )?;
    }
    Ok(())
}

fn check_ledger(db: &Connection, d: &Definition, address: &Address) -> Result<Option<String>> {
    let schema = quote(&address.database);
    if !storage::exists(db, &address.database, "_tq_ingestion")?
        || !storage::exists(db, &address.database, &address.table)?
    {
        return Err(LOST.into());
    }
    let record: Option<(String, String, Option<String>)> = db
        .query_row(
            &format!("SELECT target,digest,key_digest FROM {schema}._tq_ingestion WHERE history=?"),
            [&address.table],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let (owner, digest, key_digest) = record.ok_or(LOST)?;
    if owner != d.target {
        return Err("refresh: ingested_at identity already belongs to another target".into());
    }
    // A row absent from state may still be needed later. Verify the entire
    // ledger, including keys deleted within a single publication.
    if discovery::table_fingerprint(db, address)? != digest {
        return Err(LOST.into());
    }
    Ok(key_digest)
}

fn pair_digest(
    db: &Connection,
    d: &Definition,
    fact: &FactContract,
    address: &Address,
) -> Result<Option<String>> {
    pairs(d, fact, address)
        .map(|p| {
            if !storage::exists(db, &p.database, &p.table)? {
                return Err(LOST.into());
            }
            discovery::table_fingerprint(db, &p)
        })
        .transpose()
}

fn missing_pair(d: &Definition, logical: &[String], pairs: &Address) -> String {
    format!(
        "NOT EXISTS(SELECT 1 FROM {} h WHERE {} AND {})",
        table(pairs),
        matches(logical, "k"),
        matches(&row_key(&d.key), "p")
    )
}

fn check_state(
    db: &Connection,
    d: &Definition,
    fact: &FactContract,
    address: &Address,
) -> Result<()> {
    // Verification also runs on read-only connections. Bind the typed
    // constant once even if both the ledger and the pair lookup need it.
    let fixed = fact.fixed.as_ref().map(fixed_value).transpose()?;
    let key = fact_key(fact, "?1");
    let mismatch = pairs(d, fact, address)
        .map(|p| format!(" OR {}", missing_pair(d, &key, &p)))
        .unwrap_or_default();
    let invalid: bool = db.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM {} r LEFT JOIN {} h ON {}
                 WHERE h.ingested_at IS NULL OR h.ingested_at IS NOT r.{}{mismatch})",
            table(&d.address),
            table(address),
            matches(&key, "k"),
            quote(&fact.ingested_at)
        ),
        rusqlite::params_from_iter(fixed),
        |r| r.get(0),
    )?;
    if invalid {
        return Err("refresh: current ingested_at or row key differs from its fact history".into());
    }
    Ok(())
}

pub(super) fn verify(db: &Connection, d: &Definition, scope: &AccessScope) -> Result<()> {
    if let Some(fact) = &d.fact {
        let address = ledger(d, fact, scope);
        if check_ledger(db, d, &address)? != pair_digest(db, d, fact, &address)? {
            return Err(LOST.into());
        }
        check_state(db, d, fact, &address)?;
    }
    Ok(())
}

// Fixed-width UTC makes SQLite's binary order chronological, including
// comparisons between an exact second and its fractional successors.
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

fn stage(
    db: &Connection,
    d: &Definition,
    fact: &FactContract,
    address: &Address,
    batch: &Batch,
    delivery: &str,
) -> Result<()> {
    // SQLite views cannot contain bind parameters. Keep the literal typed
    // in the connection instead of spelling a float or NUL-containing text
    // as SQL. No fixed component is expected from the supplier.
    let fixed = if let Some(role) = &fact.fixed {
        db.execute(
            "CREATE TEMP TABLE IF NOT EXISTS _tq_fixed_role(batch INTEGER PRIMARY KEY, value ANY) STRICT",
            [],
        )?;
        db.execute(
            "INSERT INTO temp._tq_fixed_role VALUES(?, ?)",
            params![batch.batch_id, fixed_value(role)?],
        )?;
        format!(
            "(SELECT value FROM temp._tq_fixed_role WHERE batch={})",
            batch.batch_id
        )
    } else {
        String::new()
    };
    let key = fact_key(fact, &fixed);
    let raw_key = key.join(", ");
    let history = table(address);
    if let Some(p) = pairs(d, fact, address) {
        // The two unique indexes retain at most one pair on either side.
        // Rechecking every update against those pairs detects reassignment
        // even inside a cancelled or breaking sequence. Deletes only carry
        // the physical key and must never establish a correspondence.
        let row_key = row_key(&d.key).join(", ");
        db.execute(
            &format!(
                "INSERT INTO {} SELECT {row_key}, {raw_key} FROM ({delivery}) r
              WHERE r._op='update' ON CONFLICT DO NOTHING",
                table(&p)
            ),
            [],
        )?;
        let sql = format!(
            "SELECT 'conflicting physical and logical fact keys' AS violation,
                    r._batch_id, r._seq, {row_key}, {raw_key}
             FROM ({delivery}) r WHERE r._op='update' AND {}",
            missing_pair(d, &key, &p)
        );
        jobs::check(
            db,
            &format!("batch_{}_identity", batch.batch_id),
            &sql,
            &d.key,
        )?;
    }
    // The registry supplies a single timestamp for all operations in this
    // batch. First update wins, even when a later delete cancels the patch.
    db.execute(
        &format!(
            "INSERT INTO {history}
                  SELECT ?, {raw_key} FROM ({delivery}) r
                  WHERE r._op='update' ON CONFLICT DO NOTHING"
        ),
        [instant(batch)?],
    )?;
    let name = quote(&Stage::Delivery(batch.batch_id).name());
    let slot = quote(&fact.ingested_at);
    let join = matches(&key, "k");
    db.execute(
        &format!(
            "CREATE TEMP VIEW {name} AS
            SELECT r.*, CASE WHEN r._op='update' THEN h.ingested_at END AS {slot}
            FROM ({delivery}) r LEFT JOIN {history} h ON {join}"
        ),
        [],
    )?;
    Ok(())
}

pub(super) fn prepare(
    db: &Connection,
    plan: &RefreshPlan,
    bound: &Discovery,
    settings: &Settings,
) -> Result<()> {
    let d = &plan.definition;
    let previous = bound.previous.as_ref();
    let old = previous.and_then(|r| r.definition.fact.as_ref());
    let same = previous.is_some_and(|r| d.can_transfer_fact_history(&r.definition));
    if previous.is_some()
        && !same
        && (old.is_some() || d.fact.is_some())
        && plan.action != Action::Reset
    {
        return Err(
            "refresh: changed fact identity requires an explicit reset and new snapshot".into(),
        );
    }
    let Some(fact) = &d.fact else {
        return deliveries(db, d, bound, settings, None);
    };
    if !same && old.is_some_and(|prior| prior.identity == fact.identity) {
        return Err("refresh: incompatible key layout for the same fact identity".into());
    }
    let address = ledger(d, fact, &settings.scope);
    let schema = quote(&address.database);
    db.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS {schema}._tq_ingestion(
        history TEXT PRIMARY KEY, target TEXT NOT NULL, digest TEXT NOT NULL, key_digest TEXT) STRICT;"
    ))?;
    if !same {
        // A new identity starts on an explicit snapshot. If it has been
        // used before, even a reset must preserve its archived history.
        if storage::exists(db, &address.database, &address.table)? {
            // The previous physical mapping belongs to a retired input.
            let _ = check_ledger(db, d, &address)?;
        } else {
            let lost: bool = db.query_row(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM {schema}._tq_ingestion WHERE history=?)
                        OR EXISTS(SELECT 1 FROM {schema}._tq_publications WHERE target=?
                              AND json_extract(receipt, '$.definition.fact.identity')=?)"
                ),
                params![address.table, d.target, fact.identity],
                |r| r.get(0),
            )?;
            if lost {
                return Err(LOST.into());
            }
            create(db, fact, &address, None)?;
        }
    }
    if previous.is_none() || plan.action == Action::Reset {
        if let Some(p) = pairs(d, fact, &address) {
            create(db, fact, &p, Some(&d.key))?;
        }
    }

    deliveries(db, d, bound, settings, Some((fact, &address)))
}

fn deliveries(
    db: &Connection,
    d: &Definition,
    bound: &Discovery,
    settings: &Settings,
    history: Option<(&FactContract, &Address)>,
) -> Result<()> {
    // The bound interval is validated as a contiguous, increasing prefix.
    // Order by batch, never by event time, row version or publication clock.
    for input in bound.intervals.iter().filter(|i| !i.batches.is_empty()) {
        if history.is_none() && input.batches.iter().all(|b| b.schema_version.is_none()) {
            continue; // unversioned direct read
        }
        let deliveries = discovery::deliveries(db, d, settings, &input.batches)?;
        if deliveries.len() != input.batches.len() {
            return Err("registry: incomplete delivery mapping".into());
        }
        for (batch, delivery) in input.batches.iter().zip(deliveries) {
            if let Some((fact, address)) = history {
                stage(db, d, fact, address, batch, &delivery)?;
            } else {
                let name = quote(&Stage::Delivery(batch.batch_id).name());
                db.execute(&format!("CREATE TEMP VIEW {name} AS {delivery}"), [])?;
            }
        }
    }
    Ok(())
}

pub(super) fn save(db: &Connection, d: &Definition, scope: &AccessScope) -> Result<()> {
    let Some(fact) = &d.fact else { return Ok(()) };
    let address = ledger(d, fact, scope);
    check_state(db, d, fact, &address)?;
    let schema = quote(&address.database);
    let digest = discovery::table_fingerprint(db, &address)?;
    let key_digest = pair_digest(db, d, fact, &address)?;
    db.execute(
        &format!(
            "INSERT INTO {schema}._tq_ingestion VALUES(?,?,?,?)
        ON CONFLICT(history) DO UPDATE SET digest=excluded.digest, key_digest=excluded.key_digest"
        ),
        params![address.table, d.target, digest, key_digest],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
