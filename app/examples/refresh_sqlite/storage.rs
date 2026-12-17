//! Durable state. Receipt metadata is serialized in the consumer's database.
//! Keys, old and new values and masks are always actual SQLite columns.
use super::*;

pub(super) fn validate(d: &Definition) -> Result<()> {
    let name = d.address.table.to_ascii_lowercase();
    if name.starts_with("_tq_")
        || name.ends_with("_changes")
        || name.starts_with("sqlite_")
        || matches!(
            d.address.database.to_ascii_lowercase().as_str(),
            "temp" | "main"
        )
    {
        return Err("refresh: reserved SQLite table or database name".into());
    }
    let mut names = BTreeSet::new();
    for slot in &d.slots {
        let n = slot.name.to_ascii_lowercase();
        if matches!(n.as_str(), "updated_at" | "_batch_id")
            || n.starts_with("_tq_")
            || !names.insert(n)
        {
            return Err("refresh: reserved or duplicate SQLite column".into());
        }
        affinity(slot)?;
    }
    Ok(())
}

pub(super) fn exists(db: &Connection, database: &str, name: &str) -> Result<bool> {
    Ok(db.query_row(
        &format!(
            "SELECT EXISTS (SELECT 1 FROM {}.sqlite_schema WHERE name=? COLLATE NOCASE)",
            quote(database)
        ),
        [name],
        |r| r.get(0),
    )?)
}

// A legacy table can have this suffix. Reserve only the actual catalogue
// of a managed history, including retired histories with retained heads.
pub(super) fn is_batch_table(db: &Connection, address: &Address) -> Result<bool> {
    let name = address.table.to_ascii_lowercase();
    let Some(owner) = name
        .strip_suffix(BATCHES_SUFFIX)
        .or_else(|| name.strip_suffix("__typeql_keys"))
    else {
        return Ok(false);
    };
    if !exists(db, &address.database, "_tq_heads")? {
        return Ok(false);
    }
    let schema = quote(&address.database);
    Ok(db.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM {schema}._tq_heads h
             LEFT JOIN {schema}._tq_runs r USING(plan_id)
             WHERE h.address=? COLLATE NOCASE
               AND (r.receipt IS NULL OR json_type(r.receipt,'$.definition.history')='object'))"
        ),
        [owner],
        |r| r.get(0),
    )?)
}

pub(super) fn initialize(db: &Connection, d: &Definition) -> Result<()> {
    let schema = quote(&d.address.database);
    db.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS {schema}._tq_runs(
            plan_id TEXT PRIMARY KEY, plan TEXT NOT NULL, receipt TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS {schema}._tq_heads(
            target TEXT PRIMARY KEY, address TEXT NOT NULL UNIQUE COLLATE NOCASE, plan_id TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS {schema}._tq_publications(
            target TEXT, generation TEXT, version INTEGER, receipt TEXT NOT NULL,
            logical_rows INTEGER NOT NULL, breaking INTEGER NOT NULL,
            PRIMARY KEY(target,generation,version)
         );
         CREATE TABLE IF NOT EXISTS {schema}._tq_batches(
            target TEXT, generation TEXT, batch_id INTEGER, batch TEXT NOT NULL,
            PRIMARY KEY(target,generation,batch_id)
         );"
    ))?;
    Ok(())
}

pub(super) fn replay(
    db: &Connection,
    d: &Definition,
    plan_id: &str,
) -> Result<Option<RefreshReceipt>> {
    let sql = format!(
        "SELECT receipt FROM {}._tq_runs WHERE plan_id=?",
        quote(&d.address.database)
    );
    let json: Option<String> = db.query_row(&sql, [plan_id], |r| r.get(0)).optional()?;
    Ok(json.map(|s| serde_json::from_str(&s)).transpose()?)
}

pub(super) fn head(
    db: &Connection,
    address: &Address,
    scope: &AccessScope,
) -> Result<Option<RefreshReceipt>> {
    Ok(checked_head(db, address, scope)?.map(|(_, receipt)| receipt))
}

// Bind both halves of a run to the key that selected it. A receipt can
// be individually valid and still belong to a different publication.
fn checked_run(
    target: &str,
    plan_id: &str,
    plan: &str,
    receipt: &str,
) -> Result<(RefreshPlan, RefreshReceipt)> {
    let plan: RefreshPlan = serde_json::from_str(plan)?;
    let receipt: RefreshReceipt = serde_json::from_str(receipt)?;
    if plan.plan_id != plan_id
        || plan.definition.target != target
        || plan.request.dialect != "sqlite"
    {
        return Err("refresh: saved run does not match the publication owner or plan".into());
    }
    plan.accept(&receipt)
        .map_err(|_| "refresh: invalid saved run or receipt")?;
    Ok((plan, receipt))
}

// Publication holds an IMMEDIATE transaction and needs only the protected
// ownership and cursor. Only release and transfer verify the archive.
pub(super) fn owned_head(
    db: &Connection,
    address: &Address,
    scope: &AccessScope,
) -> Result<Option<(RefreshPlan, RefreshReceipt)>> {
    let schema = quote(&address.database);
    if !exists(db, &address.database, "_tq_heads")? {
        return Ok(None);
    }
    if is_batch_table(db, address)? {
        return Err("refresh: reserved history batch registry".into());
    }
    let sql = format!(
        "SELECT h.address, h.target, h.plan_id, r.plan, r.receipt
         FROM {schema}._tq_heads h LEFT JOIN {schema}._tq_runs r USING(plan_id)
         WHERE h.address=?"
    );
    let mut statement = db.prepare(&sql)?;
    let mut rows = statement.query([&address.table])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let (plan, receipt) = checked_run(
        row.get_ref(1)?.as_str()?,
        row.get_ref(2)?.as_str()?,
        row.get_ref(3)?.as_str()?,
        row.get_ref(4)?.as_str()?,
    )?;
    if row.get_ref(0)?.as_str()? != address.table
        || receipt.scope != *scope
        || receipt.publication.address != *address
        || !exists(db, &address.database, &address.table)?
    {
        return Err(
            "refresh: unavailable or modified state, changed scope or physical address".into(),
        );
    }
    Ok(Some((plan, receipt)))
}

// An append after discovery does not invalidate the selected prefix.
pub(super) fn history_at(
    db: &Connection,
    head: &RefreshReceipt,
    to: &Position,
) -> Result<(RefreshPlan, RefreshReceipt)> {
    let schema = quote(&to.address.database);
    let (id, plan, receipt): (String, String, String) = db.query_row(
        &format!(
            "SELECT r.plan_id,r.plan,r.receipt FROM {schema}._tq_publications p
         JOIN {schema}._tq_runs r ON r.plan_id=json_extract(p.receipt,'$.plan_id')
         WHERE p.target=? AND p.generation=? AND p.version=?"
        ),
        params![head.definition.target, to.generation, to.version],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    let (plan, r) = checked_run(&head.definition.target, &id, &plan, &receipt)?;
    if r.scope != head.scope || r.definition != head.definition || &r.publication != to {
        return Err("refresh: changed history publication".into());
    }
    Ok((plan, r))
}

pub(super) fn checked_head(
    db: &Connection,
    address: &Address,
    scope: &AccessScope,
) -> Result<Option<(RefreshPlan, RefreshReceipt)>> {
    let Some((plan, receipt)) = owned_head(db, address, scope)? else {
        return Ok(None);
    };
    if db.query_row(
        &format!("SELECT count(*) FROM {}", table(address)),
        [],
        |r| r.get::<_, u64>(0),
    )? != receipt.counters.rows_after
    {
        return Err(
            "refresh: unavailable or modified state, changed scope or physical address".into(),
        );
    }
    states::verify(db, &receipt)?;
    Ok(Some((plan, receipt)))
}

/// Verify keeps the publication at the same position, with a different
/// head plan. Only the original writing run can attest the archived cut.
pub(super) fn check_publication(db: &Connection, receipt: &RefreshReceipt) -> Result<()> {
    let schema = quote(&receipt.publication.address.database);
    let sql = format!("SELECT plan, receipt FROM {schema}._tq_runs WHERE plan_id=?");
    let mut statement = db.prepare(&sql)?;
    let mut rows = statement.query([&receipt.plan_id])?;
    let row = rows
        .next()?
        .ok_or("refresh: missing original publication run")?;
    let (plan, original) = checked_run(
        &receipt.definition.target,
        &receipt.plan_id,
        row.get_ref(0)?.as_str()?,
        row.get_ref(1)?.as_str()?,
    )?;
    if plan.action == Action::Verify || original != *receipt {
        return Err("refresh: archived publication differs from its writing run".into());
    }
    Ok(())
}

pub(super) fn uninitialized(db: &Connection, d: &Definition) -> Result<bool> {
    let a = &d.address;
    let schema = quote(&a.database);
    if d.history.is_some()
        && (exists(db, &a.database, &a.batches().table)?
            || exists(db, &a.database, &a.key_image().table)?)
    {
        return Ok(false);
    }
    Ok(!exists(db, &a.database, &format!("{}_CHANGES", a.table))?
        && (!exists(db, &a.database, "_tq_publications")?
            || !db.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM {schema}._tq_publications WHERE target=?)"),
                [&d.target],
                |r| r.get::<_, bool>(0),
            )?))
}

pub(super) fn save(db: &Connection, plan: &RefreshPlan, r: &RefreshReceipt) -> Result<()> {
    let d = &r.definition;
    let schema = quote(&d.address.database);
    let program = serde_json::to_string(plan)?;
    let json = serde_json::to_string(r)?;
    // Recovery sends these two JSON objects verbatim as values in the
    // fixed {"recovered":{"plan":…,"receipt":…}} envelope. SQL escaping
    // and job results can exceed the planner's binary message size.
    const RECOVERY_PAYLOAD: usize = typeql_protocol::protocol::MAX_MESSAGE_BYTES - 64;
    if program
        .len()
        .checked_add(json.len())
        .is_none_or(|n| n > RECOVERY_PAYLOAD)
    {
        let reason = "refresh: recovery reply exceeds the size budget for this publication";
        return Err(reason.into());
    }
    db.execute(
        &format!("INSERT INTO {schema}._tq_runs VALUES(?,?,?)"),
        params![r.plan_id, program, json],
    )?;
    if plan.action != Action::Verify {
        let logical_rows = r.counters.inserted + r.counters.deleted + r.counters.updated;
        // A contract boundary invalidates old transition assumptions for
        // readers that span it, even when the data itself did not change.
        let invalidated = r.breaking
            || plan
                .request
                .discovery
                .as_ref()
                .ok_or("missing bound discovery")?
                .previous
                .as_ref()
                .is_some_and(|p| plan.migration.transitions || p.definition.contract != d.contract);
        db.execute(
            &format!("INSERT INTO {schema}._tq_publications VALUES(?,?,?,?,?,?)"),
            params![
                d.target,
                r.publication.generation,
                r.publication.version,
                json,
                logical_rows,
                invalidated
            ],
        )?;
        for i in &plan
            .request
            .discovery
            .as_ref()
            .ok_or("missing bound discovery")?
            .intervals
        {
            for b in &i.batches {
                db.execute(
                    &format!("INSERT INTO {schema}._tq_batches(target,generation,batch_id,batch) VALUES(?,?,?,?)"),
                    params![
                        d.target,
                        i.to.generation,
                        b.batch_id,
                        serde_json::to_string(b)?
                    ],
                )?;
            }
        }
    }

    let n = if let Some(previous) = &plan
        .request
        .discovery
        .as_ref()
        .ok_or("missing bound discovery")?
        .previous
    {
        db.execute(&format!("UPDATE {schema}._tq_heads SET plan_id=? WHERE target=? AND address=? AND plan_id=?"),
            params![r.plan_id,d.target,d.address.table,previous.plan_id])?
    } else {
        db.execute(
            &format!("INSERT INTO {schema}._tq_heads VALUES(?,?,?)"),
            params![d.target, d.address.table, r.plan_id],
        )?
    };
    if n != 1 {
        return Err("stale: publication predecessor changed".into());
    }
    Ok(())
}

// STRICT ANY keeps large integer observations exact even inside Number slots.
// A CHECK narrows ANY to the two SQLite numeric storage classes.
pub(super) fn affinity(slot: &Slot) -> Result<&'static str> {
    match slot.ty.as_str() {
        "int" | "bool" => Ok("INTEGER"),
        "text" | "date" | "timestamp" | "time" => Ok("TEXT"),
        _ if slot.has_numeric_classes() => Ok("ANY"),
        _ => Err("refresh: unsupported SQLite physical type".into()),
    }
}

/// Match the compiler's SameObservation when validating and composing
/// endpoints. A Number's native cast can distinguish INTEGER from REAL.
/// Key lookups still match numeric equals across storage classes.
pub(super) fn different(slot: &Slot, left: &str, right: &str) -> String {
    let distinct = format!("{left} IS NOT {right}");
    if slot.has_numeric_classes() {
        format!("({distinct} OR typeof({left}) <> typeof({right}))")
    } else {
        distinct
    }
}

fn column(slot: &Slot, prefix: &str, required: bool) -> Result<String> {
    let name = quote(&format!("{prefix}{}", slot.name));
    let null = if required && !slot.nullable {
        " NOT NULL"
    } else {
        ""
    };
    let check = match slot.ty.as_str() {
        "bool" => format!(" CHECK({name} IN (0,1))"),
        "decimal" | "double" => format!(" CHECK(typeof({name}) IN ('null','integer','real'))"),
        _ => String::new(),
    };
    Ok(format!("{name} {}{null}{check}", affinity(slot)?))
}

fn journal_columns(slot: &Slot) -> Result<Vec<String>> {
    Ok(vec![
        column(slot, "old_", false)?,
        column(slot, "new_", false)?,
        format!("{} INTEGER", quote(&format!("changed_{}", slot.name))),
    ])
}

// SQLite UNIQUE allows repeated NULLs. A separate null bit for each component
// removes that exception without conflating a real empty string with NULL.
pub(super) fn unique_key(d: &Definition, prefix: &str) -> String {
    keys(d, |k| unique_part(&format!("{prefix}{k}")), ", ")
}

pub(super) fn unique_part(name: &str) -> String {
    let col = quote(name);
    format!("{col} IS NULL, ifnull({col},'')")
}

pub(super) fn change_columns(d: &Definition) -> Result<String> {
    let mut fields = vec![
        "was_present INTEGER NOT NULL".to_owned(),
        "is_present INTEGER NOT NULL".to_owned(),
    ];
    for slot in &d.slots {
        if d.key.contains(&slot.name) {
            fields.push(column(slot, "key_", true)?);
        }
        fields.extend(journal_columns(slot)?);
    }
    Ok(fields.join(", "))
}

pub(super) fn prepare(
    db: &Connection,
    d: &Definition,
    previous: Option<&RefreshReceipt>,
    action: Action,
    copies: &BTreeMap<String, String>,
) -> Result<()> {
    let schema = quote(&d.address.database);
    let current = table(&d.address);
    let log = journal(d);
    let old = if action == Action::Reset && d.history.is_none() {
        let prior = previous.ok_or("refresh: reset requires previous generation")?;
        let archive = format!("_tq_archive_{}", prior.publication.generation);
        // A modern SQLite RENAME also rewrites views, triggers and foreign
        // keys. Compare their definitions inside this transaction and roll
        // back rather than silently redirecting a consumer to the archive.
        db.execute(
            &format!(
                "CREATE TEMP TABLE _tq_dependencies AS
            SELECT type,name,sql FROM {schema}.sqlite_schema
            WHERE type IN ('view','trigger','table') AND name NOT IN (?,?)"
            ),
            params![d.address.table, format!("{}_CHANGES", d.address.table)],
        )?;
        db.execute_batch(&format!(
            "ALTER TABLE {current} RENAME TO {};
            ALTER TABLE {log} RENAME TO {};",
            quote(&archive),
            quote(&format!("{archive}_changes"))
        ))?;
        let rewritten: bool = db.query_row(
            &format!(
                "SELECT EXISTS(SELECT * FROM temp._tq_dependencies EXCEPT
              SELECT type,name,sql FROM {schema}.sqlite_schema)"
            ),
            [],
            |r| r.get(0),
        )?;
        if rewritten {
            return Err(
                "refresh: reset would redirect a dependent view, trigger or foreign key".into(),
            );
        }
        None
    } else {
        previous.map(|r| &r.definition)
    };
    if let Some(before) = old {
        if action == Action::Reset {
            let prior = previous.ok_or("refresh: transfer requires previous history")?;
            let archive = quote(&format!(
                "_tq_archive_{}_changes",
                prior.publication.generation
            ));
            let id = uuid::Uuid::new_v4().simple();
            let log_name = quote(&format!("{}_CHANGES", d.address.table));
            let changes = change_columns(before)?;
            let change_key = unique_key(before, "key_");
            let lookup = keys(before, |k| quote(&format!("key_{k}")), ", ");
            db.execute_batch(&format!(
                "ALTER TABLE {log} RENAME TO {archive};
CREATE TABLE {log} (version INTEGER NOT NULL,{changes}) STRICT;
CREATE UNIQUE INDEX {schema}._tq_version_{id} ON {log_name} (version,{change_key});
CREATE INDEX {schema}._tq_history_{id} ON {log_name} (version,{lookup});"
            ))?;
        }
        if !d.same_row_key(before)
            || before.slots.iter().any(|a| {
                !d.slots
                    .iter()
                    .any(|b| a.name == b.name && a.ty == b.ty && a.nullable == b.nullable)
            })
        {
            return Err("refresh: incompatible schema requires a new generation".into());
        }
        for slot in d
            .slots
            .iter()
            .filter(|s| !before.slots.iter().any(|x| x.name == s.name))
        {
            db.execute(
                &format!(
                    "ALTER TABLE {current} ADD COLUMN {}",
                    column(slot, "", false)?
                ),
                [],
            )?;
            for field in journal_columns(slot)? {
                db.execute(&format!("ALTER TABLE {log} ADD COLUMN {field}"), [])?;
            }
        }
        // A second binding of an existing value is a layout change. Keep
        // timestamps and change masks untouched, including on a no-op delta.
        if !copies.is_empty() {
            let assignments = copies
                .iter()
                .map(|(to, from)| format!("{} = {}", quote(to), quote(from)))
                .collect::<Vec<_>>()
                .join(", ");
            db.execute(&format!("UPDATE {current} SET {assignments}"), [])?;
        }
    } else {
        let layout = d
            .slots
            .iter()
            .map(|s| column(s, "", true))
            .collect::<Result<Vec<_>>>()?
            .join(", ");
        let changes = change_columns(d)?;
        let key = unique_key(d, "");
        let change_key = unique_key(d, "key_");
        let id = uuid::Uuid::new_v4().simple();
        db.execute_batch(&format!(
            "CREATE TABLE {current} ({layout}, updated_at INTEGER NOT NULL) STRICT;
             CREATE UNIQUE INDEX {schema}._tq_key_{id} ON {} ({key});
             CREATE TABLE {log} (version INTEGER NOT NULL,{changes}) STRICT;
             CREATE UNIQUE INDEX {schema}._tq_version_{id} ON {} (version,{change_key});",
            quote(&d.address.table),
            quote(&format!("{}_CHANGES", d.address.table))
        ))?;
        if !d.key.is_empty() {
            // The unique expression indexes enforce nullable identity but
            // cannot answer k.ID IS j.key_ID. Without a physical key lookup,
            // each first-version join scans every change at that version.
            db.execute_batch(&format!(
                "CREATE INDEX {schema}._tq_lookup_{id} ON {} ({});
                 CREATE INDEX {schema}._tq_history_{id} ON {} (version, {});",
                quote(&d.address.table),
                keys(d, quote, ", "),
                quote(&format!("{}_CHANGES", d.address.table)),
                keys(d, |k| quote(&format!("key_{k}")), ", "),
            ))?;
        }
    }
    // Checks and the first patch see copied slots and the NULL baseline
    // of independent properties in the new fact layout.
    // Derived targets still use the previous layout for comparison.
    let fields = slots(
        if d.history.is_some() {
            d
        } else {
            old.unwrap_or(d)
        },
        quote,
    );
    if let Some(h) = &d.history {
        let cols = h.pair_fields();
        let name = quote(&d.address.table);
        let indexes = [cols, vec![h.generation.clone(), h.batch_id.clone()]];
        for columns in indexes {
            let id = fingerprint(&(&d.address, &columns));
            let columns = columns
                .iter()
                .map(|n| quote(n))
                .collect::<Vec<_>>()
                .join(",");
            db.execute_batch(&format!(
                "CREATE INDEX IF NOT EXISTS {schema}._tq_probe_{id} ON {name}({columns})"
            ))?;
        }
    }
    let changes = change_columns(d)?;
    let key = unique_key(d, "key_");
    let baseline = quote(&Stage::Old.name());
    db.execute_batch(&format!(
        "CREATE TEMP TABLE _tq_delta ({changes}) STRICT;
         CREATE UNIQUE INDEX temp._tq_once ON _tq_delta ({key});
         CREATE TEMP VIEW {baseline} AS SELECT {fields} FROM {current};"
    ))?;
    if !d.key.is_empty() {
        db.execute(
            &format!(
                "CREATE INDEX temp._tq_lookup ON _tq_delta ({})",
                keys(d, |k| quote(&format!("key_{k}")), ", ")
            ),
            [],
        )?;
    }
    Ok(())
}

/// One first-before row for each key in the half-open history interval.
pub(super) fn first_changes(d: &Definition, from: u64, to: u64) -> String {
    let log = journal(d);
    if d.key.is_empty() {
        return format!(
            "SELECT * FROM {log} WHERE version > {from} AND version <= {to}
             ORDER BY version LIMIT 1"
        );
    }
    let key = keys(
        d,
        |k| format!("{} AS {}", quote(&format!("key_{k}")), quote(k)),
        ", ",
    );
    let group = keys(d, |k| quote(&format!("key_{k}")), ", ");
    let matches = key_match(d, "k", "j");
    format!(
        "SELECT j.* FROM {log} j JOIN
            (SELECT {key}, min(version) AS _tq_first FROM {log}
             WHERE version > {from} AND version <= {to} GROUP BY {group}) k
         ON j.version=k._tq_first AND {matches}"
    )
}

// Reconstruct the consumer's lower bound, even when it skipped many versions.
// First-before includes a presence bit; the value of a nullable key component
// never serves as evidence of presence.
pub(super) fn pin_history(db: &Connection, i: &Interval) -> Result<()> {
    let Some(d) = i.definition.as_ref() else {
        return Ok(());
    };
    let Some(h) = &d.history else { return Ok(()) };
    let input = d.input.as_ref().ok_or("missing history input")?;
    let pin = i
        .ancestors
        .iter()
        .find(|p| &p.address == input)
        .ok_or("missing accepted history position")?;
    let at = quote(&Stage::At(&d.address).name());
    db.execute_batch(&format!(
        "CREATE TEMP VIEW {at} AS SELECT * FROM {} WHERE {} <> '{}' OR {} <= {}",
        table(&d.address),
        quote(&h.generation),
        pin.generation.replace('\'', "''"),
        quote(&h.batch_id),
        pin.version
    ))?;
    Ok(())
}

pub(super) fn prior_input(db: &Connection, i: &Interval) -> Result<()> {
    let Some(from) = &i.from else { return Ok(()) };
    let d = i.definition.as_ref().ok_or("missing managed input")?;
    let suffix = d.address.stage_suffix();
    let changed = quote(&Stage::Changed(&d.address).name());
    let before = quote(&Stage::Before(&d.address).name());
    let current = if d.history.is_some() {
        quote(&Stage::At(&d.address).name())
    } else {
        table(&d.address)
    };
    // Publish only the actual previous layout. A column added after the
    // lower bound has no old value; a nullable placeholder is not evidence.
    let receipt: String = db.query_row(
        &format!(
            "SELECT receipt FROM {}._tq_publications WHERE target=? AND generation=? AND version=?",
            quote(&d.address.database)
        ),
        params![d.target, from.generation, from.version],
        |r| r.get(0),
    )?;
    let old: RefreshReceipt = serde_json::from_str(&receipt)?;
    check_publication(db, &old)?;
    if old.publication != *from
        || old.definition.target != d.target
        || !old.definition.same_row_key(d)
    {
        return Err("refresh: unavailable prior key or layout".into());
    }
    let mut fields = slots(&old.definition, |k| format!("s.{}", quote(k)));
    let mut old_fields = slots(&old.definition, |k| {
        format!("j.{}", quote(&format!("old_{k}")))
    });
    for added in d
        .slots
        .iter()
        .filter(|s| !old.definition.slots.iter().any(|o| o.name == s.name))
    {
        let origin = if d.history.is_some() {
            d.history_copy_source(&old.definition, added).ok().flatten()
        } else {
            old.definition
                .slots
                .iter()
                .find(|o| o.formula == added.formula)
        };
        if let Some(origin) = origin {
            let alias = quote(&added.name);
            fields.push_str(&format!(", s.{} AS {alias}", quote(&origin.name)));
            old_fields.push_str(&format!(
                ", j.{} AS {alias}",
                quote(&format!("old_{}", origin.name))
            ));
        }
    }
    let earliest = first_changes(d, from.version, i.to.version);
    let join_s = key_match(d, "s", "j");
    let first = quote(&format!("_tq_first_{suffix}"));
    let first_index = quote(&format!("_tq_first_idx_{suffix}"));
    let first_key = keys(d, |k| quote(&format!("key_{k}")), ", ");
    let result_key = if d.key.is_empty() {
        "1 AS _tq_unit".into()
    } else {
        keys(
            d,
            |k| format!("j.{} AS {}", quote(&format!("key_{k}")), quote(k)),
            ", ",
        )
    };
    let mut differs = vec!["j.was_present<>(s.updated_at IS NOT NULL)".to_owned()];
    differs.extend(old.definition.slots.iter().map(|slot| {
        let k = &slot.name;
        different(
            slot,
            &format!("s.{}", quote(k)),
            &format!("j.{}", quote(&format!("old_{k}"))),
        )
    }));
    let different = differs.join(" OR ");
    // Reuse the same first-before rows for every candidate job. A -> B -> A
    // and absent -> inserted -> deleted cancel across publication boundaries.
    db.execute_batch(&format!(
        "CREATE TEMP TABLE {first} AS {earliest};
         CREATE INDEX temp.{first_index} ON {first} ({first_key});
         CREATE TEMP VIEW {changed} AS
             SELECT {result_key} FROM {first} j LEFT JOIN {current} s ON {join_s}
              WHERE {different};
         CREATE TEMP VIEW {before} AS
             SELECT {fields} FROM {current} s
              WHERE NOT EXISTS (SELECT 1 FROM {first} j WHERE {join_s})
             UNION ALL
             SELECT {old_fields} FROM {first} j WHERE j.was_present;"
    ))?;
    Ok(())
}
