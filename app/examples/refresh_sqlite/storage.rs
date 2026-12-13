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
        if matches!(
            n.as_str(),
            "updated_at" | "_op" | "_batch_id" | "_seq" | "_updated_at"
        ) || n.starts_with("_tq_")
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
    let schema = quote(&address.database);
    if !exists(db, &address.database, "_tq_heads")? {
        return Ok(None);
    }
    let sql = format!(
        "SELECT r.receipt FROM {schema}._tq_heads h LEFT JOIN {schema}._tq_runs r USING(plan_id)
         WHERE h.address=?"
    );
    let json: Option<String> = db
        .query_row(&sql, [&address.table], |r| r.get(0))
        .optional()?;
    let Some(json) = json else { return Ok(None) };
    let receipt: RefreshReceipt = serde_json::from_str(&json)?;
    if receipt.scope != *scope
        || receipt.publication.address != *address
        || !exists(db, &address.database, &address.table)?
        || db.query_row(
            &format!("SELECT count(*) FROM {}", table(address)),
            [],
            |r| r.get::<_, u64>(0),
        )? != receipt.counters.rows_after
    {
        return Err(
            "refresh: unavailable or modified state, changed scope or physical address".into(),
        );
    }
    Ok(Some(receipt))
}

pub(super) fn accepted(db: &Connection, d: &Definition, generation: &str) -> Result<Vec<Batch>> {
    let sql = format!(
        "SELECT batch FROM {}._tq_batches WHERE target=? AND generation=? ORDER BY batch_id",
        quote(&d.address.database)
    );
    let mut statement = db.prepare(&sql)?;
    let rows = statement.query_map(params![d.target, generation], |row| row.get::<_, String>(0))?;
    rows.map(|json| Ok(serde_json::from_str(&json?)?)).collect()
}

pub(super) fn save(db: &Connection, plan: &RefreshPlan, r: &RefreshReceipt) -> Result<()> {
    let d = &r.definition;
    let schema = quote(&d.address.database);
    let json = serde_json::to_string(r)?;
    db.execute(
        &format!("INSERT INTO {schema}._tq_runs VALUES(?,?,?)"),
        params![r.plan_id, serde_json::to_string(plan)?, json],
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
                .unwrap()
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
        for i in &plan.request.discovery.as_ref().unwrap().intervals {
            for b in &i.batches {
                db.execute(
                    &format!("INSERT INTO {schema}._tq_batches VALUES(?,?,?,?)"),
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
    let n = if let Some(previous) = &plan.request.discovery.as_ref().unwrap().previous {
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
fn affinity(slot: &Slot) -> Result<&'static str> {
    match slot.ty.as_str() {
        "int" | "bool" => Ok("INTEGER"),
        "text" | "date" | "timestamp" | "time" => Ok("TEXT"),
        "decimal" | "double" | "variant" => Ok("ANY"),
        _ => Err("refresh: unsupported SQLite physical type".into()),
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
    keys(
        d,
        |k| {
            let col = quote(&format!("{prefix}{k}"));
            format!("{col} IS NULL, ifnull({col},'')")
        },
        ", ",
    )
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
) -> Result<()> {
    let schema = quote(&d.address.database);
    let current = table(&d.address);
    let log = journal(d);
    let old = if action == Action::Reset {
        let prior = previous.ok_or("refresh: reset requires previous generation")?;
        let archive = format!("_tq_archive_{}", prior.publication.generation);
        db.execute_batch(&format!(
            "ALTER TABLE {current} RENAME TO {};
            ALTER TABLE {log} RENAME TO {};",
            quote(&archive),
            quote(&format!("{archive}_changes"))
        ))?;
        None
    } else {
        previous.map(|r| &r.definition)
    };
    if let Some(before) = old {
        if d.key != before.key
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
            db.execute(
                &format!(
                    "CREATE INDEX {schema}._tq_lookup_{id} ON {} ({})",
                    quote(&d.address.table),
                    keys(d, quote, ", ")
                ),
                [],
            )?;
        }
    }
    // A view preserves the PREVIOUS layout across compatible ALTER TABLE.
    let fields = slots(old.unwrap_or(d), quote);
    let changes = change_columns(d)?;
    let key = unique_key(d, "key_");
    db.execute_batch(&format!(
        "CREATE TEMP TABLE _tq_delta ({changes}) STRICT;
         CREATE UNIQUE INDEX temp._tq_once ON _tq_delta ({key});
         CREATE TEMP VIEW _tq_old AS SELECT {fields} FROM {current};"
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

// An unproduced referencing table has no facts to check. Expose that empty
// relation inside the transaction only. Never publish it as a new source.
pub(super) fn empty_checks(db: &Connection, plan: &RefreshPlan) -> Result<Vec<String>> {
    let mut temporary = Vec::new();
    for (address, slots) in &plan.check_reads {
        if !exists(db, &address.database, &address.table)? {
            let name = table(address);
            let columns = slots
                .iter()
                .map(|s| column(s, "", false))
                .collect::<Result<Vec<_>>>()?
                .join(", ");
            db.execute(&format!("CREATE TABLE {name} ({columns}) STRICT"), [])?;
            temporary.push(name);
        }
    }
    Ok(temporary)
}

// Reconstruct the consumer's lower bound, even when it skipped many versions.
// First-before includes a presence bit; the value of a nullable key component
// never serves as evidence of presence.
pub(super) fn prior_input(db: &Connection, i: &Interval) -> Result<()> {
    let Some(from) = &i.from else { return Ok(()) };
    let d = i.definition.as_ref().unwrap();
    let suffix = format!("{}_{}", d.address.database, d.address.table);
    let changed = quote(&format!("_tq_changed_{suffix}"));
    let before = quote(&format!("_tq_before_{suffix}"));
    let current = table(&d.address);
    let log = journal(d);
    let fields = slots(d, |k| format!("s.{}", quote(k)));
    let old_fields = slots(d, |k| format!("j.{}", quote(&format!("old_{k}"))));
    let group = if d.key.is_empty() {
        String::new()
    } else {
        format!(
            " GROUP BY {}",
            keys(d, |k| quote(&format!("key_{k}")), ", ")
        )
    };
    let key = if d.key.is_empty() {
        "1 AS _tq_unit".into()
    } else {
        keys(
            d,
            |k| format!("{} AS {}", quote(&format!("key_{k}")), quote(k)),
            ", ",
        )
    };
    let join_s = key_match(d, "s", "j");
    let join_j = key_match(d, "k", "j");
    let range = format!("version > {} AND version <= {}", from.version, i.to.version);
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
    differs.extend(d.slots.iter().map(|slot| {
        let k = &slot.name;
        format!("s.{} IS NOT j.{}", quote(k), quote(&format!("old_{k}")))
    }));
    let different = differs.join(" OR ");
    // Reuse the same first-before rows for every candidate job. A -> B -> A
    // and absent -> inserted -> deleted cancel across publication boundaries.
    db.execute_batch(&format!(
        "CREATE TEMP TABLE {first} AS
             SELECT j.* FROM {log} j JOIN
                 (SELECT {key}, min(version) AS _tq_first FROM {log} WHERE {range}{group}) k
              ON j.version=k._tq_first AND {join_j};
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
