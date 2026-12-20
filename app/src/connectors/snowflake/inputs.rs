//! Snowflake metadata reads pinned by target and input positions.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

mod archive;
mod draft;
pub(super) use draft::draft;
mod state;
use archive::Archive;
pub(super) use archive::{history_bound, prior_input, replay};
pub(super) use state::{layouts, state_hash};

/// One statement for all active ingest targets. Only the local operator
/// uses this observation. It is never a proof for a write or release.
pub(crate) fn ingest_heads(
    scope: &AccessScope,
    runs_schema: Option<&str>,
    targets: &[&str],
) -> std::result::Result<Vec<RefreshReceipt>, String> {
    let db = Db::open_for_generation(scope, runs_schema)
        .map_err(|_| "server: cannot open active Snowflake run archive")?;
    let names = targets
        .iter()
        .map(|name| lit(name))
        .collect::<Vec<_>>()
        .join(",");
    let predicate =
        format!("TARGET IN ({names}) QUALIFY RUN_SEQ = MAX(RUN_SEQ) OVER (PARTITION BY TARGET)");
    archive::runs(&db, &predicate, None)
        .map(|runs| runs.into_iter().map(|run| run.receipt).collect())
        .map_err(|_| "server: cannot confirm Snowflake ingest heads".into())
}

fn key(db: &Db, a: &Address) -> String {
    SchemaProfile::Snowflake.resolved_key(a, &db.database)
}

pub(super) fn discover(db: &Db, plan: &RefreshPlan, time: u64) -> Result<Discovery> {
    let d = &plan.definition;
    let bound = plan.request.discovery.as_ref();
    let mut archive = if plan.request.reset {
        Archive::read(db, &d.address, Some(&d.target))?
    } else {
        Archive::recent(db, &d.address, Some(&d.target), None)?
    };
    let previous = archive.as_ref().map(|a| a.head.receipt.clone());
    if bound.is_some_and(|p| p.previous != previous) {
        return Err("stale: Snowflake publication predecessor changed".into());
    }
    if let Some(old) = &previous {
        let prior = &old.definition.input;
        if plan.request.reset {
            if let (Some(ar), Some(input)) = (&archive, &d.input) {
                let used = ar
                    .writes
                    .iter()
                    .filter_map(|run| run.receipt.definition.input.as_ref());
                fresh_generation(db, input, used)?;
            }
        } else if prior != &d.input {
            return Err("refresh: changing input requires an explicit reset".into());
        }
    }
    if plan.request.reset || previous.as_ref().is_some_and(|r| r.definition != *d) {
        if !plan.request.reset {
            archive = Archive::read(db, &d.address, Some(&d.target))?;
        }
        state::verify(db, plan, archive.as_ref())?;
    } else {
        state::verify_layout(db, plan, previous.as_ref().map(|r| &r.definition))?;
    }
    let mut discovery = Discovery {
        version: plan.version,
        plan_id: bound.map_or(&plan.plan_id, |p| &p.plan_id).clone(),
        scope: db.scope.clone(),
        capabilities: Capabilities {
            transactions: true,
            atomic_switch: false,
            pinned_reads: true,
            consistent_inputs: true,
        },
        pin: String::new(),
        now: time,
        previous,
        intervals: Vec::new(),
        history: None,
    };
    let mut missing = false;
    for a in &plan.reads {
        if d.input.as_ref() == Some(a) {
            let prior = archive.as_ref().map(|ar| &ar.head.plan);
            let (raw, history) = registry::discover(db, plan, prior, time)?;
            discovery.intervals.push(raw);
            discovery.history = Some(history);

            continue;
        }
        let lower = discovery
            .previous
            .as_ref()
            .and_then(|r| r.positions.iter().find(|p| &p.address == a));
        let mut source = Archive::recent(db, a, None, lower)?;
        if let (Some(ar), Some(pin)) = (
            &source,
            bound.and_then(|b| b.intervals.iter().find(|i| &i.to.address == a)),
        ) {
            let latest = &ar.head.receipt;
            // Another acceptance only appends states. Reconstruct the
            // original proof from the exact publication in the run log.
            if latest.definition.history.is_some()
                && pin.definition.as_ref() == Some(&latest.definition)
                && latest.publication.generation == pin.to.generation
                && latest.publication.version > pin.to.version
            {
                source = Some(Archive::pinned_history(db, &pin.to, lower)?);
            }
        }
        if let Some(ar) = &source {
            state::verify_layout(db, &ar.head.plan, Some(&ar.head.receipt.definition))?;
        }
        let from = discovery
            .previous
            .as_ref()
            .and_then(|r| r.positions.iter().find(|p| &p.address == a))
            .cloned();
        if let Some(ar) = source {
            discovery.intervals.push(managed(db, &ar, from, time)?);
        } else if let Some(generation) = ordinary(db, a)? {
            discovery.intervals.push(Interval {
                from,
                to: Position {
                    address: a.clone(),
                    generation,
                    version: 1,
                },
                volume: None,
                publications: Vec::new(),
                definition: None,
                ancestors: Vec::new(),
                history: false,
                breaking: false,
                lag: None,
                batches: Vec::new(),
            });
        } else {
            missing = true;
        }
    }
    if missing {
        return Err(InputIssue::MissingInput.into());
    }
    let inputs = &discovery.intervals;
    check_addresses(
        db,
        std::iter::once(&d.address).chain(&plan.reads).chain(
            inputs
                .iter()
                .flat_map(|i| i.ancestors.iter().map(|p| &p.address)),
        ),
    )?;
    if !Lineage::new(SchemaProfile::Snowflake).compatible(&d.address, inputs, None) {
        return Err(InputIssue::InconsistentLineage.into());
    }
    let independent = needs_coordination(inputs);
    if independent && !db.coordinated {
        return Err("refresh: independent Snowflake inputs require coordinated delivery".into());
    }
    if discovery.history.is_some() {
        registry::bind_approvals(db, plan, &mut discovery)?;
    }
    discovery.pin = db.archive_pin(fingerprint(&(
        &db.database,
        &db.schema,
        &db.scope,
        d,
        &discovery.previous,
        &discovery.intervals,
        &discovery.history,
        independent,
    )));
    Ok(discovery)
}

fn fresh_generation<'a>(
    db: &Db,
    input: &Address,
    mut used: impl Iterator<Item = &'a Address>,
) -> Result<()> {
    let physical = key(db, input);
    if used.any(|a| key(db, a) == physical) {
        return Err("refresh: reset requires an input address never used by this target".into());
    }
    Ok(())
}

fn needs_coordination(inputs: &[Interval]) -> bool {
    inputs.len() > 1
        && (!inputs.iter().any(|outer| {
            inputs
                .iter()
                .all(|other| other.to == outer.to || outer.ancestors.contains(&other.to))
        }))
}

fn ordinary(db: &Db, address: &Address) -> Result<Option<String>> {
    if db.named_slot().is_some() && db.physical(address)? != *address {
        // A view has no journal. It must still be a managed publication.
        return Ok(None);
    }
    let journal = state::companion(address, "_CHANGES");
    if state::exists(db, &journal)? {
        // A provisioned but uninitialized managed input is unavailable.
        // Never reinterpret an orphaned publication as an ordinary table.
        for a in [address, &journal] {
            if !db
                .query(&format!("SELECT 1 FROM {} LIMIT 1", table(a)))?
                .is_empty()
            {
                return Err("refresh: unowned Snowflake publication or journal".into());
            }
        }
        return Ok(None);
    }
    if !state::exists(db, address)? {
        return Ok(None);
    }
    Ok(Some(registry::table_fingerprint(db, address)?))
}

fn managed(db: &Db, archive: &Archive, from: Option<Position>, time: u64) -> Result<Interval> {
    let r = &archive.head.receipt;
    let to = &r.publication;
    let lower = from
        .as_ref()
        .filter(|p| p.generation == to.generation)
        .map_or(0, |p| p.version);
    if lower > to.version {
        return Err("refresh: Snowflake publication regressed".into());
    }
    let mut expected = 0u64;
    let mut breaking = false;
    for run in &archive.writes {
        let publication = &run.receipt.publication;
        if publication.generation == to.generation && publication.version > lower {
            let c = &run.receipt.counters;
            expected = expected
                .checked_add(c.inserted)
                .and_then(|n| n.checked_add(c.updated))
                .and_then(|n| n.checked_add(c.deleted))
                .ok_or("refresh: Snowflake journal count overflow")?;
            breaking |= run.receipt.breaking;
        }
    }
    let formula_view = r.definition.view && r.definition.history.is_none();
    let history = !formula_view && from.as_ref().is_none_or(|p| p.generation == to.generation);
    let mut evidence = BTreeMap::new();
    archive.proofs(db, &mut evidence)?;
    let mut ancestors = r.positions.clone();
    ancestors.extend_from_slice(&r.ancestors);
    ancestors.sort();
    let lag = publication_age(
        archive
            .writes
            .last()
            .ok_or("refresh: empty archive")?
            .bound()?,
        time,
    );
    Ok(Interval {
        volume: (!formula_view).then_some(InputVolume {
            scope: r.scope.clone(),
            publication: to.clone(),
            from: from.clone(),
            rows: r.counters.rows_after,
            journal_rows: (history && from.is_some()).then_some(expected),
        }),
        from,
        to: to.clone(),
        publications: evidence.into_values().collect(),
        definition: Some(r.definition.clone()),
        ancestors,
        history,
        breaking,
        lag,
        batches: Vec::new(),
    })
}

fn publication_age(bound: &Discovery, time: u64) -> Option<u64> {
    let elapsed = time.checked_sub(bound.now)?;
    bound
        .intervals
        .iter()
        .try_fold(0_u64, |lag, i| Some(lag.max(i.lag?)))?
        .checked_add(elapsed)
}

fn archive_fingerprint(archive: &Archive) -> String {
    fingerprint(
        &archive
            .writes
            .iter()
            .map(|run| (&run.plan.plan_id, &run.hash, &run.receipt))
            .collect::<Vec<_>>(),
    )
}

pub(super) type Archives = BTreeMap<Address, BTreeMap<Address, (Position, BTreeMap<u64, Batch>)>>;

/// Re-bind the cut to this database and schema. A valid release may lag,
/// in which case there is no common cut for data-test SQL to observe.
pub(super) fn verification_archives(
    db: &Db,
    request: &ReleaseRequest,
    snapshot: &ReleaseSnapshot,
) -> Result<Option<Archives>> {
    let mut contents = Vec::new();
    let mut accepted = BTreeMap::new();
    for head in &snapshot.heads {
        let d = &head.definition;
        let archive = Archive::read(db, &d.address, Some(&d.target))?
            .ok_or("data tests: missing publication archive")?;
        if archive.head.receipt != *head {
            return Err("data tests: changed release head".into());
        }
        contents.push(archive_fingerprint(&archive));
        if d.history.is_some() {
            let mut generations = BTreeMap::new();
            for run in &archive.writes {
                let [p] = run.receipt.positions.as_slice() else {
                    return Err("data tests: missing history source".into());
                };
                generations.insert(p.address.clone(), p.clone());
            }
            let mut evidence = BTreeMap::new();
            for (a, p) in generations {
                evidence.insert(a.clone(), (p, archive.batches(&a, db.trusted)?));
            }
            if accepted.insert(d.address.clone(), evidence).is_some() {
                return Err("data tests: duplicate release target".into());
            }
        }
    }
    let (pin, ordinary) = release_inputs(db, request, &contents)?;
    if snapshot.pin != pin {
        return Err("data tests: changed publication pin".into());
    }
    Ok(positions_current(db, snapshot, &ordinary).then_some(accepted))
}

/// ReleaseRequest::accept permits independent roots to lag. A verification
/// query reads the physical heads together, so even an unchanged result
/// must have been computed from exactly those positions.
pub(super) fn positions_current(
    db: &Db,
    snapshot: &ReleaseSnapshot,
    ordinary: &BTreeMap<String, String>,
) -> bool {
    let heads = &snapshot.heads;
    let mut inputs = heads
        .iter()
        .flat_map(|h| h.positions.iter().chain(&h.ancestors));
    let managed = heads
        .iter()
        .map(|h| (&h.publication.address, &h.publication))
        .collect::<BTreeMap<_, _>>();
    let mut raw = BTreeMap::new();
    for head in heads {
        let Some(address) = &head.definition.input else {
            continue;
        };
        let [source] = head.positions.as_slice() else {
            return false;
        };
        // The archive pins the consumed prefix. A newer supplier batch may
        // legitimately wait for the next scheduled ingestion.
        if source.address != *address
            || source.generation != fingerprint(address)
            || source.version == 0
            || managed.contains_key(address)
            || ordinary.contains_key(&key(db, address))
            || raw
                .insert(address, source)
                .is_some_and(|prior| prior != source)
        {
            return false;
        }
    }
    inputs.all(|position| {
        let address = &position.address;
        if let Some(current) = managed.get(address).or_else(|| raw.get(address)) {
            return *current == position;
        }
        position.version == 1 && ordinary.get(&key(db, address)) == Some(&position.generation)
    })
}

pub(super) fn exists_for_verification(db: &Db, address: &Address) -> Result<bool> {
    state::exists(db, address)
}

/// Checks and release inspection bind the same immutable contents.
pub(super) fn release_pin(
    db: &Db,
    request: &ReleaseRequest,
    contents: &[String],
) -> Result<String> {
    Ok(release_inputs(db, request, contents)?.0)
}

fn release_inputs(
    db: &Db,
    request: &ReleaseRequest,
    contents: &[String],
) -> Result<(String, BTreeMap<String, String>)> {
    let managed = db.release_pin(contents);
    if request.ordinary.is_empty() {
        return Ok((managed, BTreeMap::new()));
    }
    check_addresses(db, request.targets.values().chain(&request.ordinary))?;
    let mut ordinary = BTreeMap::new();
    for a in &request.ordinary {
        if Archive::read(db, a, None)?.is_some() {
            return Err("refresh: ordinary table overlaps a managed publication".into());
        }
        ordinary.insert(key(db, a), registry::table_fingerprint(db, a)?);
    }
    let pin = fingerprint(&("Snowflake release inputs", managed, &ordinary));
    Ok((pin, ordinary))
}

pub(super) fn inspect(db: &Db, request: &ReleaseRequest) -> Result<ReleaseSnapshot> {
    request.validate()?;
    if request.dialect != "snowflake" || db.scope != request.scope {
        return Err("refresh: wrong release dialect or scope".into());
    }
    let mut heads = Vec::new();
    let mut evidence = BTreeMap::new();
    let mut contents = Vec::new();
    let mut raw = BTreeSet::new();
    for (name, a) in &request.targets {
        let archive = Archive::read(db, a, Some(name))?
            .ok_or_else(|| format!("refresh: missing Snowflake release head for {name}"))?;
        let r = &archive.head.receipt;
        for run in &archive.writes {
            if let Some(history) = &run.bound()?.history {
                raw.extend(
                    history
                        .formats
                        .values()
                        .map(|format| format.address.clone()),
                );
            }
        }
        state::verify(db, &archive.head.plan, Some(&archive))?;
        archive.proofs(db, &mut evidence)?;
        heads.push(r.clone());
        contents.push(archive_fingerprint(&archive));
    }
    check_addresses(
        db,
        request
            .targets
            .values()
            .chain(&request.ordinary)
            .chain(&raw)
            .chain(
                heads
                    .iter()
                    .flat_map(|r| r.positions.iter().chain(&r.ancestors).map(|p| &p.address)),
            ),
    )?;
    check_companions(
        &db.database,
        heads.iter().map(|r| &r.definition),
        request
            .targets
            .values()
            .chain(&request.ordinary)
            .chain(&raw),
    )?;
    let targets = request
        .targets
        .values()
        .map(|a| key(db, a))
        .collect::<BTreeSet<_>>();
    if raw.iter().any(|a| targets.contains(&key(db, a))) {
        return Err("refresh: a raw history part overlaps a managed target".into());
    }
    let snapshot = ReleaseSnapshot {
        version: request.version,
        scope: db.scope.clone(),
        request_id: fingerprint(request),
        pin: release_pin(db, request, &contents)?,
        heads,
        publications: evidence.into_values().collect(),
    };
    request.accept(&snapshot)?;
    Ok(snapshot)
}

#[cfg(test)]
pub(super) mod tests;
