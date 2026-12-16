//! Validate one delivery without advancing a refresh position. All SQL here
//! reads immutable publications under the loader's coordinated writer revision.
//! Only the draft and its patch occupy temporary tables.
use super::*;
use registry::draft::pending_formats;
use std::collections::BTreeSet;
use typeql_core::refresh::{HistoryDelivery, HistoryProbe};

fn carriers<'a>(
    db: &Db,
    plan: &'a RefreshPlan,
    mut rows: impl Iterator<Item = &'a Address> + Clone,
) -> Result<()> {
    let d = &plan.definition;
    check_addresses(
        db,
        std::iter::once(&d.address)
            .chain(&plan.reads)
            .chain(rows.clone()),
    )?;
    check_companions(
        &db.database,
        std::iter::once(d).chain(&plan.check_definitions),
        rows.clone(),
    )?;
    if rows.any(|a| a == &d.address || plan.check_definitions.iter().any(|c| c.address == *a)) {
        return Err("registry: raw input aliases a managed target".into());
    }
    Ok(())
}

pub(in super::super) fn check_draft(
    p: &mut Program,
    db: &Db,
    plan: &RefreshPlan,
    batch: &HistoryBatch,
    formats: &BTreeMap<u64, HistorySchema>,
    delivery: &HistoryDelivery,
    cut: inputs::Draft,
    others: &[Address],
) -> Result<()> {
    let d = &plan.definition;
    let input = d.input.as_ref().ok_or("missing history input")?;
    let history = d.history.as_ref().ok_or("missing history contract")?;
    let id = batch.batch_id;
    let accepted = cut.accepted;
    let generation = fingerprint(input);
    let pending = pending_formats(db, d, accepted, id, formats)?;
    carriers(
        db,
        plan,
        formats.values().chain(pending.values()).map(|s| &s.address),
    )?;
    // Omitted carriers were enumerated on this writer revision by measure.
    for address in others {
        p.require(format!(
            r#"NOT EXISTS (SELECT 1 FROM {} WHERE "_batch_id"={id})"#,
            table(address)
        ));
    }
    prepare(p, d, history, formats, batch, &generation)?;

    let columns = d
        .slots
        .iter()
        .map(|s| quote(&s.name))
        .collect::<Vec<_>>()
        .join(", ");
    let previous = prior_sql(db, d, &pending, accepted, id, &generation, Scope::History)?;
    let prior = quote("_tq_published_pairs");
    p.ddl(format!("CREATE TEMPORARY VIEW {prior} AS {previous}"));
    let rows = old_rows(batch, &prior);
    let old = first_pairs(d, history, &generation, &rows, !pending.is_empty())?;
    p.ddl(format!(
        "CREATE TEMPORARY VIEW {} AS {old}",
        quote(&Stage::Old.name())
    ));

    let mut patched = false;
    let mut peers = BTreeSet::new();
    let prefix = format!("batch_{id}_pending_reference_");
    let jobs = &delivery.jobs;
    for (index, job) in jobs.iter().enumerate() {
        if !program::one_query(&job.sql) {
            return Err("server: expected a single draft query".into());
        }
        match job.role {
            JobRole::Check if job.id.starts_with(&prefix) => {
                let check = plan
                    .check_definitions
                    .iter()
                    .find(|def| {
                        let name = format!("{prefix}{}_", def.address.stage_suffix());
                        job.id
                            .strip_prefix(&name)
                            .is_some_and(|suffix| suffix.parse::<usize>().is_ok())
                    })
                    .ok_or("missing pending reference target")?;
                if !patched || check.history.is_none() {
                    return Err("unexpected pending reference check".into());
                }
                if peers.insert(&check.address) {
                    let through = *cut
                        .peers
                        .get(&check.address)
                        .ok_or("missing external history cut")?;
                    peer(p, db, plan, check, through, id, &delivery.probes)?;
                }
                p.guard(
                    &format!(
                        "SELECT COUNT(*)=0 FROM (SELECT 1 FROM ({}) LIMIT 1)",
                        job.sql
                    ),
                    program::PENDING_REFERENCE,
                );
            }
            JobRole::Check => p.check(&input.scan(), &job.id, &job.sql),
            JobRole::Patch { batch: Some(n) } if n == id && !patched => {
                append(p, d, None, id, &job.sql, &columns)?;
                patched = true;
                if index + 1 == jobs.len() {
                    continue;
                }
                // With no raw tail the target already contains one row per
                // pair and the integrity jobs can probe it directly.
                let rows = if pending.is_empty() {
                    prior.clone()
                } else {
                    probe_rows(d, &d.address, id, &prior, &delivery.probes)?
                };
                let first = first_pairs(d, history, &generation, &rows, !pending.is_empty())?;
                p.ddl(format!(
                    "CREATE TEMPORARY VIEW {} AS \
                     {first} \
                     UNION ALL SELECT {columns} FROM {}",
                    quote(&Stage::Before(&d.address).name()),
                    quote(&Stage::Changed(&d.address).name()),
                ));
            }
            _ => return Err("unexpected draft job or delivery number".into()),
        }
    }
    if !patched {
        return Err("server: missing draft patch".into());
    }
    Ok(())
}

// Only non-monotone external references receive such jobs. Keep every
// intermediate state, including Deleted: even a later resurrection cannot
// make an earlier conflict safe to apply. The actual probe is planner SQL.
fn peer(
    p: &mut Program,
    db: &Db,
    plan: &RefreshPlan,
    other: &Definition,
    accepted: u64,
    id: u64,
    probes: &BTreeSet<HistoryProbe>,
) -> Result<()> {
    let input = other
        .input
        .as_ref()
        .ok_or("missing external history input")?;
    let source = input.scan();
    let generation = fingerprint(input);
    p.require(publish::guard_sql(&source, &generation));
    let latest = registry::draft::tail(db, &source)?.map_or(0, |b| b.batch_id);
    let end = latest.checked_add(1).ok_or("external batch overflow")?;
    let pending = pending_formats(db, other, accepted, end, &BTreeMap::new())?;
    carriers(db, plan, pending.values().map(|s| &s.address))?;
    let sql = prior_sql(
        db,
        other,
        &pending,
        accepted,
        end,
        &generation,
        Scope::Pending,
    )?;
    let sql = pending_rows(other, &plan.definition.address, id, &sql, probes)?;
    p.ddl(format!(
        "CREATE TEMPORARY VIEW {} AS {sql}",
        quote(&Stage::Before(&other.address).name())
    ));
    Ok(())
}

// A protected redelivery of an already materialized state cannot change
// current(). Exclude it only for the exact pair and the same typed payload.
// The managed history includes any completed migration. Arrival metadata
// differs on a repeat, even for an otherwise identical observation.
fn pending_rows(
    other: &Definition,
    local: &Address,
    id: u64,
    tail: &str,
    probes: &BTreeSet<HistoryProbe>,
) -> Result<String> {
    let h = other.history.as_ref().ok_or("missing external history")?;
    let hits = probe_rows(other, local, id, "tail", probes)?;
    let fields = h
        .branches
        .values()
        .flat_map(|branch| branch.keys())
        .chain([&h.version])
        .collect::<BTreeSet<_>>();
    let mut same = vec![r#"m."id"=r."id" AND m."revision"=r."revision""#.to_string()];
    for name in fields {
        let c = quote(name);
        same.push(format!("m.{c} IS NOT DISTINCT FROM r.{c}"));
    }
    Ok(format!(
        "WITH tail AS ({tail}) SELECT r.* FROM {hits} r \
         WHERE NOT EXISTS (SELECT 1 FROM {} m WHERE {})",
        table(&other.address),
        same.join(" AND ")
    ))
}

enum Scope {
    History,
    Pending,
}

// The raw tail is a logical relation, not a series of jobs. Join the manifest
// on the physical format as well as the branch and number: two mappings can
// point to one table, and it can also contain unrelated, unpublished drafts.
fn prior_sql(
    db: &Db,
    d: &Definition,
    pending: &BTreeMap<u64, HistorySchema>,
    accepted: u64,
    id: u64,
    generation: &str,
    scope: Scope,
) -> Result<String> {
    let h = d.history.as_ref().ok_or("missing history contract")?;
    let columns = d
        .slots
        .iter()
        .map(|s| quote(&s.name))
        .collect::<Vec<_>>()
        .join(", ");
    let source = lit(&d.input.as_ref().ok_or("missing history input")?.scan());
    let manifest = table(&db.registry);
    let filter = match scope {
        Scope::History => "",
        Scope::Pending => " WHERE FALSE",
    };
    let mut relations = vec![format!(
        "SELECT {columns} FROM {}{filter}",
        table(&d.address)
    )];
    for (&number, schema) in pending {
        let version = schema.version;
        let carrier = table(&schema.address);
        let fields = projection(&d.slots, h, schema, generation)?;
        relations.push(format!(
            "SELECT {fields} FROM (\
               SELECT r.* FROM {carrier} r INNER JOIN {manifest} m \
                 ON m.SOURCE={source} AND m.VERSION={version} AND m.SCHEMA_VERSION={number} \
                AND m.BATCH_ID=r.\"_batch_id\" \
                AND m.BATCH_ID>{accepted} AND m.BATCH_ID<{id}\
             )"
        ));
    }
    Ok(relations.join(" UNION ALL "))
}

// A carried-over generation precedes every batch of this generation. The
// active target has at most one such predecessor per pair. Group the typed
// values too, so no difference between historical observations is hidden.
// Metadata aliases all identify the same first accepted delivery.
fn first_pairs(
    d: &Definition,
    h: &HistoryContract,
    generation: &str,
    rows: &str,
    pending: bool,
) -> Result<String> {
    let role = |name: &str| {
        d.slots
            .iter()
            .find(|s| s.name == name)
            .map(|s| &s.formula)
            .ok_or("missing history metadata column")
    };
    let series = role(&h.generation)?;
    let batch = role(&h.batch_id)?;
    let mut groups = Vec::new();
    let mut fields = Vec::new();
    for s in &d.slots {
        let c = quote(&s.name);
        if pending && (&s.formula == series || &s.formula == batch) {
            fields.push(format!(
                "COALESCE(MIN(CASE WHEN {} <> {} THEN {c} END), MIN({c})) AS {c}",
                quote(&h.generation),
                lit(generation)
            ));
        } else {
            groups.push(c.clone());
            fields.push(c);
        }
    }
    let mut sql = format!("SELECT {} FROM {rows}", fields.join(", "));
    if pending {
        sql.push_str(&format!(" GROUP BY {}", groups.join(", ")));
    }
    Ok(sql)
}

// Restrict the input to first_pairs, which also removes overlaps between
// probes. Each semijoin uses a complete typed tuple from a single local row.
// In particular, current() needs all revisions of each requested id.
fn probe_rows(
    d: &Definition,
    local_address: &Address,
    id: u64,
    prior: &str,
    probes: &BTreeSet<HistoryProbe>,
) -> Result<String> {
    let mut matched = Vec::new();
    for probe in probes.iter().filter(|p| p.address == d.address) {
        if probe.columns.is_empty() || probe.columns.len() != probe.local_fields.len() {
            return Err("server: incomplete history probe".into());
        }
        let local = if probe.changed {
            Stage::Changed(local_address)
        } else {
            Stage::Delivery(id)
        };
        let op = if probe.null_safe {
            "IS NOT DISTINCT FROM"
        } else {
            "="
        };
        let mut keys = probe
            .columns
            .iter()
            .zip(&probe.local_fields)
            .map(|(remote, field)| format!("p.{} {op} d.{}", quote(remote), quote(field)))
            .collect::<Vec<_>>();
        let mut branch = String::new();
        if let Some(version) = probe.version {
            let h = d.history.as_ref().ok_or("missing history contract")?;
            let tag = quote(&h.version);
            keys.push(format!("d.{tag}={version}"));
            branch = format!("p.{tag}={version} AND ");
        }
        matched.push(format!(
            "SELECT p.* FROM {prior} p WHERE {branch}EXISTS \
             (SELECT 1 FROM {} d WHERE {})",
            quote(&local.name()),
            keys.join(" AND ")
        ));
    }
    if matched.is_empty() {
        if local_address != &d.address {
            return Err("server: missing external history probe".into());
        }
        // An outgoing link to another history probes only that history.
        return Ok(format!("{prior} WHERE FALSE"));
    }
    Ok(format!("({})", matched.join(" UNION ALL ")))
}

// The baseline consumed by the ordinary normalization jobs is deliberately
// narrower than the post-state used for references and uniqueness.
fn old_rows(batch: &HistoryBatch, prior: &str) -> String {
    match batch.kind {
        BatchKind::Delta => format!(
            "{prior} p WHERE EXISTS (SELECT 1 FROM {} d \
             WHERE d.\"id\"=p.\"id\" AND d.\"revision\"=p.\"revision\")",
            quote(&Stage::Delivery(batch.batch_id).name()),
        ),
        // Coverage includes absent and deleted IDs. Checking the maximum
        // also suffices for conflicts: a lower snapshot revision is invalid
        // regardless of the older payload, a higher one is necessarily new.
        BatchKind::Snapshot => format!(
            "{prior} p INNER JOIN (SELECT \"id\", MAX(\"revision\") AS \"revision\" \
             FROM {prior} GROUP BY \"id\") tips USING (\"id\", \"revision\")"
        ),
    }
}

#[cfg(test)]
mod tests;
