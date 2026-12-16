//! Bind the compiler's delivery checks without inventing a materialized
//! receipt. Stage::Old contains only exact hits and, for a snapshot, one
//! maximum per known id. Stage::Before provides indexed integrity lookups.
use super::*;

pub(super) fn cursor(tx: &Transaction, settings: &Settings, plan: &RefreshPlan) -> Result<u64> {
    let d = &plan.definition;
    let input = d.input.as_ref().ok_or("missing history input")?;
    let mut accepted = 0;
    if let Some((_, receipt)) = storage::owned_head(tx, &d.address, &settings.scope)? {
        let [position] = receipt.positions.as_slice() else {
            return Err("invalid accepted cursor".into());
        };
        if receipt.definition != *d
            || position.address != *input
            || position.generation != fingerprint(input)
        {
            return Err("stale: wrong managed predecessor".into());
        }
        accepted = position.version;
    } else if storage::exists(tx, &d.address.database, &d.address.table)?
        || !storage::uninitialized(tx, d)?
    {
        return Err("stale: unowned history".into());
    }
    // Related inputs stay on the coordinated managed cut in the same
    // transaction. No unprocessed records from another source participate.
    for (a, _) in &plan.check_reads {
        if a.database != d.address.database
            || a.table.eq_ignore_ascii_case(&d.address.table)
            || a.table.to_ascii_lowercase().starts_with("_tq_")
            || a.table.to_ascii_lowercase().starts_with("sqlite_")
            || a.table.to_ascii_lowercase().ends_with("_changes")
        {
            return Err("invalid integrity input".into());
        }
        let expected = plan.check_definitions.iter().find(|def| def.address == *a);
        let head = storage::owned_head(tx, a, &settings.scope)?;
        let exists = storage::exists(tx, &a.database, &a.table)?;
        match (expected, head, exists) {
            (Some(def), Some((_, receipt)), true)
                if *def == receipt.definition
                    || def.same_check_layout(&receipt.definition, receipt.counters.rows_after) =>
            {
                ()
            }
            (Some(def), None, false) if storage::uninitialized(tx, def)? => continue,
            (None, None, true) => (),
            _ => return Err("stale: unowned integrity input".into()),
        }
        if !settings.coordinated {
            return Err(
                "refresh: independent inputs require TYPEQL_REFRESH_DELIVERY=coordinated".into(),
            );
        }
    }
    Ok(accepted)
}

fn old(
    tx: &Transaction,
    d: &Definition,
    batch: &HistoryBatch,
    accepted: u64,
    frontier: &Frontier,
    generation: &str,
) -> Result<()> {
    let h = d.history.as_ref().ok_or("missing history contract")?;

    let source = d.input.as_ref().ok_or("missing input")?;
    let schema = quote(&source.database);
    let delivery = quote(&Stage::Delivery(batch.batch_id).name());
    tx.execute_batch(&format!(
        "CREATE TEMP TABLE _tq_old ({});
         CREATE UNIQUE INDEX temp._tq_old_keys ON _tq_old(id,revision);
         CREATE TEMP TABLE _tq_touched(id,revision,batch_id,schema_version,digest,
                                      PRIMARY KEY(id,revision)) WITHOUT ROWID;",
        slots(d, quote)
    ))?;
    // CROSS JOIN fixes the small delivery as the outer loop, even when
    // SQLite has no statistics on a newly initialized frontier.
    let mut lookups = vec![format!("SELECT DISTINCT id,revision FROM temp.{delivery}")];
    if batch.kind == BatchKind::Snapshot {
        lookups.push(format!(
            "SELECT id,revision FROM {schema}._tq_latest WHERE source=?1"
        ));
    }
    for lookup in lookups {
        tx.execute(&format!("INSERT OR IGNORE INTO temp._tq_touched
            SELECT p.id,p.revision,p.batch_id,p.schema_version,p.digest
            FROM ({lookup}) a CROSS JOIN {schema}._tq_pairs p
            WHERE p.source=?1 AND p.id=a.id COLLATE BINARY AND p.revision=a.revision COLLATE BINARY"),
            [source.scan()])?;
    }
    // An accepted row can have proven copies added by a migration.
    // These columns need not exist in the original supplier format.
    if accepted > 0 {
        let fields = slots(d, |name| format!("m.{}", quote(name)));
        tx.execute(
            &format!(
                "INSERT INTO temp._tq_old SELECT {fields} FROM temp._tq_touched k
            CROSS JOIN {} m WHERE k.batch_id<=?1 AND m.id=k.id AND m.revision=k.revision
            AND m.{}=k.batch_id AND m.{}=?2",
                table(&d.address),
                quote(&h.batch_id),
                quote(&h.generation)
            ),
            params![accepted, generation],
        )?;
    }
    for (id, format, _) in frontier.tail(accepted) {
        let fields = states::projection(d, h, format, "?1", "k.batch_id", "?2", |name| {
            format!("r.{} COLLATE BINARY", quote(name))
        })?;
        let digest = discovery::states::row_digest(format);
        tx.execute(
            &format!(
                "INSERT INTO temp._tq_old SELECT DISTINCT {fields}
            FROM temp._tq_touched k CROSS JOIN {} r
            WHERE k.schema_version=?3 AND k.batch_id>?4 AND r._batch_id=k.batch_id
             AND r.id COLLATE BINARY=k.id AND r.revision COLLATE BINARY=k.revision
             AND {digest}=k.digest",
                table(&format.address)
            ),
            params![
                generation,
                (format.version != 0).then_some(format.version),
                id,
                accepted
            ],
        )?;
    }
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM temp._tq_touched t
        LEFT JOIN temp._tq_old o ON o.id=t.id AND o.revision=t.revision WHERE o.id IS NULL)",
        [],
        |row| row.get::<_, bool>(0),
    )? {
        return Err("stale: missing or changed indexed state".into());
    }
    Ok(())
}

// A lookup on a payload field may concern a key other than the history
// key. Keep such indexes on the original relation, using the physical
// mapping of each individual schema. No payload copy is stored here.
pub(in super::super) fn indexes<'a>(
    tx: &Transaction,
    d: &Definition,
    formats: impl Iterator<Item = &'a HistorySchema>,
    keys: &[Vec<String>],
) -> Result<()> {
    for format in formats {
        for key in keys {
            let Some(fields) = physical(d, format, key)? else {
                continue;
            };
            let columns = fields
                .iter()
                .map(|column| format!("{} COLLATE BINARY", quote(column)))
                .collect::<Vec<_>>();
            if columns.is_empty() {
                continue;
            }
            let id = fingerprint(&(&format.address, &columns));
            tx.execute(
                &format!(
                    "CREATE INDEX IF NOT EXISTS {}._tq_probe_{id} ON {} ({},_batch_id)",
                    quote(&format.address.database),
                    quote(&format.address.table),
                    columns.join(",")
                ),
                [],
            )?;
        }
    }
    Ok(())
}

fn changed(tx: &Transaction, d: &Definition, patch: &str) -> Result<()> {
    let name = quote(&Stage::Changed(&d.address).name());

    let columns = slots(d, quote);
    let fields = slots(d, |slot| quote(&format!("new_{slot}")));
    tx.execute(
        &format!("CREATE TEMP TABLE {name} ({columns},PRIMARY KEY (id,revision)) WITHOUT ROWID"),
        [],
    )?;
    tx.execute(
        &format!("INSERT INTO temp.{name} SELECT {fields} FROM ({patch})"),
        [],
    )?;
    Ok(())
}

pub(super) struct Pending<'a> {
    definition: &'a Definition,
    frontier: Frontier,
    accepted: u64,
}

// A join to a DISTINCT or compound view can cause SQLite to materialize
// the entire prefix. Drive each arm from the complete local key instead.
// The staging table has no affinity, so integers above 2^53 stay exact.
pub(in super::super) fn before(
    tx: &Transaction,
    local: &Definition,
    batch: u64,
    probes: &BTreeSet<HistoryProbe>,
    d: &Definition,
    frontier: &Frontier,
    lower: u64,
) -> Result<()> {
    let source = d.input.as_ref().ok_or("missing input")?;
    let generation = fingerprint(source);
    let own = local.address == d.address;
    let before = quote(&Stage::Before(&d.address).name());
    let columns = slots(d, quote);
    tx.execute(
        &format!("CREATE TEMP TABLE {before} ({columns}, PRIMARY KEY(id,revision)) WITHOUT ROWID"),
        [],
    )?;
    if own {
        tx.execute(
            &format!(
                "INSERT INTO temp.{before} SELECT {columns} FROM temp.{}",
                quote(&Stage::Changed(&d.address).name())
            ),
            [],
        )?;
    }
    let mut selected = false;
    for probe in probes.iter().filter(|p| p.address == d.address) {
        let wanted = wanted(probe, local, batch)?;
        selected = true;
        if own && lower > 0 {
            tx.execute(&managed_sql(d, probe, &wanted)?, [])?;
        }
        for (id, format, upper) in frontier.tail(lower) {
            if let Some(sql) = raw_sql(d, probe, format, &wanted)? {
                tx.execute(&sql, params![generation, source.scan(), id, lower, upper])?;
            }
        }
    }
    if !own && !selected {
        return Err("missing pending reference probe".into());
    }
    Ok(())
}

pub(in super::super) fn wanted(
    probe: &HistoryProbe,
    local: &Definition,
    batch: u64,
) -> Result<String> {
    if probe.columns.is_empty()
        || probe.local_fields.len() != probe.columns.len()
        || probe.null_safe != probe.version.is_some()
        || probe.version.is_some() && (!probe.changed || probe.address != local.address)
        || probe
            .local_fields
            .iter()
            .any(|field| !local.slots.iter().any(|s| s.name == *field))
    {
        return Err("invalid history probe".into());
    }
    let stage = if probe.changed {
        Stage::Changed(&local.address)
    } else {
        Stage::Delivery(batch)
    };
    let fields = probe
        .local_fields
        .iter()
        .enumerate()
        .map(|(i, f)| format!("{} AS v{i}", quote(f)))
        .collect::<Vec<_>>()
        .join(",");
    let branch = version_filter(local, probe, "")?;
    Ok(format!(
        "SELECT DISTINCT {fields} FROM temp.{} WHERE 1{branch}",
        quote(&stage.name())
    ))
}

fn version_filter(d: &Definition, probe: &HistoryProbe, prefix: &str) -> Result<String> {
    let Some(version) = probe.version else {
        return Ok(String::new());
    };
    let h = d.history.as_ref().ok_or("missing history")?;
    Ok(format!(" AND {prefix}{}={version}", quote(&h.version)))
}

fn matches(fields: &[String], probe: &HistoryProbe) -> String {
    let op = if probe.null_safe { "IS" } else { "=" };
    fields
        .iter()
        .enumerate()
        .map(|(i, field)| format!("r.{} COLLATE BINARY {op} w.v{i}", quote(field)))
        .collect::<Vec<_>>()
        .join(" AND ")
}

// Several keys or several identical raw observations may select one pair.
// Only the protected first occurrence contributes to the logical history.
pub(in super::super) fn managed_sql(
    d: &Definition,
    probe: &HistoryProbe,
    wanted: &str,
) -> Result<String> {
    if probe
        .columns
        .iter()
        .any(|field| !d.slots.iter().any(|s| s.name == *field))
    {
        return Err("missing managed probe slot".into());
    }
    let fields = slots(d, |name| format!("r.{}", quote(name)));
    Ok(format!(
        "INSERT OR IGNORE INTO temp.{} SELECT {fields} FROM ({wanted}) w CROSS JOIN {} r WHERE {}{}",
        quote(&Stage::Before(&d.address).name()), table(&d.address),
        matches(&probe.columns,probe), version_filter(d,probe,"r.")?
    ))
}

pub(in super::super) fn raw_sql(
    d: &Definition,
    probe: &HistoryProbe,
    format: &HistorySchema,
    wanted: &str,
) -> Result<Option<String>> {
    if probe
        .version
        .is_some_and(|v| u64::try_from(v).ok() != Some(format.version))
    {
        return Ok(None);
    }
    let Some(columns) = physical(d, format, &probe.columns)? else {
        if probe.null_safe {
            return Err("missing inverse probe column".into());
        }
        return Ok(None);
    };
    let h = d.history.as_ref().ok_or("missing history contract")?;
    let source = d.input.as_ref().ok_or("missing input")?;
    let version = if format.version == 0 {
        "NULL".to_string()
    } else {
        format.version.to_string()
    };
    let fields = states::projection(d, h, format, "?1", "k.batch_id", &version, |col| {
        // Equal states can differ in unused physical columns. Group only
        // indexed hits. At least one row must still witness the saved digest.
        // Fail the NOT NULL key constraint instead of filtering it out.
        if col == "id" {
            format!(
                "CASE WHEN max({}=k.digest) THEN r.id END",
                discovery::states::row_digest(format)
            )
        } else {
            format!("r.{} COLLATE BINARY", quote(col))
        }
    })?;
    // Unary + strips the affinity of the supplier expression. Without
    // this, SQLite can only use the source prefix of the ANY pair key.
    Ok(Some(format!(
        "INSERT INTO temp.{} SELECT {fields}
         FROM ({wanted}) w CROSS JOIN {} r CROSS JOIN {}._tq_pairs k
         WHERE {} AND r._batch_id>?4 AND r._batch_id<=?5 AND k.source=?2
           AND k.id=+r.id COLLATE BINARY AND k.revision=+r.revision COLLATE BINARY
           AND k.batch_id=r._batch_id AND k.schema_version=?3
         GROUP BY k.id,k.revision
         ON CONFLICT(id,revision) DO NOTHING",
        quote(&Stage::Before(&d.address).name()),
        table(&format.address),
        quote(&source.database),
        matches(&columns, probe)
    )))
}

fn physical(d: &Definition, format: &HistorySchema, key: &[String]) -> Result<Option<Vec<String>>> {
    let h = d.history.as_ref().ok_or("missing history")?;
    let roles = states::roles(d, h)?;
    let mut columns = Vec::new();
    for field in key {
        let slot = d
            .slots
            .iter()
            .find(|s| &s.name == field)
            .ok_or("missing probe slot")?;
        let name = roles.get(&slot.formula).copied().unwrap_or(&slot.name);
        if name == &h.revision {
            columns.push(name.clone());
        } else if let Some(column) = format.columns.get(name) {
            columns.push(column.clone());
        } else {
            // A missing payload role contributes NULL on other branches.
            return Ok(None);
        }
    }
    Ok(Some(columns))
}

// A reference to a non-monotone current() must not race a change of the
// same id on the other side. The compiler tests this extra view only for
// intersections. It still checks the reference against the managed cut.
pub(super) fn pending<'a>(
    tx: &Transaction,
    settings: &Settings,
    plan: &'a RefreshPlan,
    jobs: &[Job],
    batch: u64,
    installation: &str,
    lookups: &BTreeMap<Address, Vec<Vec<String>>>,
) -> Result<Vec<Pending<'a>>> {
    let mut pending = Vec::new();
    for d in &plan.check_definitions {
        let prefix = format!(
            "batch_{batch}_pending_reference_{}_",
            d.address.stage_suffix()
        );
        if !jobs.iter().any(|job| job.id.starts_with(&prefix)) {
            continue;
        }
        let input = d.input.as_ref().ok_or("missing related input")?;
        if d.history.is_none() || input.database != settings.registry.database {
            return Err("invalid related history".into());
        }
        let accepted = match storage::owned_head(tx, &d.address, &settings.scope)? {
            Some((_, receipt)) => {
                let [position] = receipt.positions.as_slice() else {
                    return Err("invalid related cursor".into());
                };
                if &position.address != input || position.generation != fingerprint(input) {
                    return Err("invalid related input generation".into());
                }
                position.version
            }
            None => 0,
        };
        let source = input.scan();
        let latest: u64 = tx.query_row(
            &format!(
                "SELECT ifnull(max(batch_id),0) FROM {} WHERE source=? COLLATE NOCASE",
                table(&settings.registry)
            ),
            [&source],
            |row| row.get(0),
        )?;
        let frontier = if accepted == latest {
            Frontier::default()
        } else {
            if latest < accepted {
                return Err("missing related delivery".into());
            }
            let verified = Frontier::verified(tx, settings, &source, None, latest, installation)?
                .ok_or("pending: related stream handover")?;
            verified.check_tail(d, accepted)?;
            if let Some(keys) = lookups.get(&d.address) {
                indexes(
                    tx,
                    d,
                    verified.tail(accepted).map(|(_, format, _)| format),
                    keys,
                )?;
            }
            verified
        };
        pending.push(Pending {
            definition: d,
            accepted,
            frontier,
        });
    }
    Ok(pending)
}

pub(super) fn check(
    tx: &Transaction,
    plan: &RefreshPlan,
    jobs: &[Job],
    probes: &BTreeSet<HistoryProbe>,
    pending: Vec<Pending<'_>>,
    frontier: &Frontier,
    registry: &HistoryRegistry,
    generation: &str,
    accepted: u64,
) -> Result<()> {
    let d = &plan.definition;
    let contract = d.history.as_ref().ok_or("missing history")?;
    let [batch] = registry.batches.as_slice() else {
        return Err("expected single delivery".into());
    };
    storage::empty_checks(tx, plan)?;
    states::stage(tx, d, contract, registry, generation)?;
    old(tx, d, batch, accepted, frontier, generation)?;
    let mut patched = false;
    for (number, job) in jobs.iter().enumerate() {
        let sql = job.sql.trim().trim_end_matches(';');
        match job.role {
            JobRole::Check
                if job
                    .id
                    .starts_with(&format!("batch_{}_pending_reference_", batch.batch_id)) =>
            {
                if tx.query_row(&format!("SELECT EXISTS({sql})"), [], |row| {
                    row.get::<_, bool>(0)
                })? {
                    return Err("pending: related delivery for this id".into());
                }
            }
            JobRole::Check => jobs::check_row(tx, &job.id, sql, &d.key, Some(contract))?,
            JobRole::Patch { batch: Some(id) } if id == batch.batch_id && !patched => {
                changed(tx, d, sql)?;
                if number + 1 < jobs.len() {
                    before(tx, d, id, probes, d, frontier, accepted)?;
                    for p in &pending {
                        before(tx, d, id, probes, p.definition, &p.frontier, p.accepted)?;
                    }
                }
                patched = true;
            }
            _ => return Err("unexpected delivery job".into()),
        }
    }
    if !patched {
        return Err("missing delivery patch".into());
    }
    Ok(())
}
