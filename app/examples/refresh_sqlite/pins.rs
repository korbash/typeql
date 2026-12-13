//! Discovery is repeated inside the write transaction. The token covers
//! check-only dependencies too, but these never enter value lineage.
use super::*;

// An FK check reads the published key image and references. Neither
// depends on which transitions the other source permits next. Compare the
// complete definitions except for that one fingerprint. In particular a
// new input, key, equation, physical type or catalogue must still block.
fn compatible_check(target: &Definition, expected: &Definition, applied: &Definition) -> bool {
    if expected == applied {
        return true;
    }
    if target.mode != Mode::Ingest || expected.mode != Mode::Ingest {
        return false;
    }
    let mut same_rules = expected.clone();
    same_rules.contract.clone_from(&applied.contract);
    same_rules.same_check_layout(applied)
}

pub(super) fn discover(
    db: &Connection,
    plan: &RefreshPlan,
    settings: &Settings,
    time: u64,
) -> Result<Discovery> {
    let d = &plan.definition;
    let previous = storage::head(db, &d.address, &settings.scope)?;
    let bound = plan.request.discovery.as_ref();
    if bound.is_some_and(|p| p.previous != previous) {
        return Err("stale: publication predecessor changed, replan".into());
    }
    if let Some(r) = &previous {
        if r.definition.target != d.target {
            return Err("refresh: physical address belongs to another publication".into());
        }
        if plan.request.reset && r.definition.input == d.input {
            return Err("refresh: reset requires a new input address".into());
        }
        if r.definition.input != d.input && !plan.request.reset {
            return Err("refresh: change of raw input requires explicit reset".into());
        }
    } else {
        if storage::exists(db, &d.address.database, &d.address.table)?
            || storage::exists(
                db,
                &d.address.database,
                &format!("{}_CHANGES", d.address.table),
            )?
        {
            return Err("refresh: unmanaged destination or reserved journal already exists".into());
        }
        let schema = quote(&d.address.database);
        if storage::exists(db, &d.address.database, "_tq_heads")?
            && db.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM {schema}._tq_heads WHERE target=?)"),
                [&d.target],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err("refresh: publication moved to another physical address".into());
        }
    }
    let mut intervals = Vec::new();
    let mut available_through = None;
    let mut checks = Vec::new();
    let mut active_checks = 0_usize;
    let mut aliases = BTreeSet::new();
    let mut missing = false;
    for a in &plan.reads {
        let from = previous
            .as_ref()
            .and_then(|r| r.positions.iter().find(|p| &p.address == a))
            .cloned();
        if d.input.as_ref() == Some(a) {
            let (interval, available) = raw(db, plan, settings, a, from, time)?;
            intervals.push(interval);
            available_through = available;
            continue;
        }
        let name = a.table.to_ascii_lowercase();
        if a.database != d.address.database
            || name == d.address.table.to_ascii_lowercase()
            || name.starts_with("_tq_")
            || name.ends_with("_changes")
            || name.starts_with("sqlite_")
            || !aliases.insert(format!("{}_{}", a.database.to_ascii_lowercase(), name))
        {
            return Err("refresh: conflicting SQLite input or unexpected database".into());
        }
        let head = storage::checked_head(db, a, &settings.scope)?;
        let exists = storage::exists(db, &a.database, &a.table)?;
        if plan.check_reads.iter().any(|(check, _)| check == a) {
            let expected = plan.check_definitions.iter().find(|d| d.address == *a);
            let hash = match (expected, head.map(|(_, receipt)| receipt), exists) {
                (Some(def), Some(r), true) if compatible_check(d, def, &r.definition) => {
                    // Pin the actual publication and its rules too. The
                    // expected definitions enter the outer pin below.
                    Some(fingerprint(&(r.publication, r.definition)))
                }
                (Some(def), None, false) if storage::uninitialized(db, def)? => None, // genuinely uninitialized inbound FK relation
                (None, None, true) => Some(discovery::table_fingerprint(db, a)?),
                _ => return Err("refresh: stale, missing or unowned integrity input".into()),
            };
            active_checks += usize::from(hash.is_some());
            checks.push((a, hash));
        } else if let Some((plan, r)) = head {
            intervals.push(managed_from_head(db, plan, r, from, time)?);
        } else if exists {
            // Ordinary tables have no journal. Their entire contents identify
            // the cut, so a change cannot masquerade as an empty interval.
            let generation = discovery::table_fingerprint(db, a)?;
            let to = Position {
                address: a.clone(),
                generation,
                version: 1,
            };
            intervals.push(Interval {
                from,
                to,
                volume: None,
                publications: vec![],
                definition: None,
                ancestors: vec![],
                history: false,
                breaking: false,
                lag: None,
                batches: vec![],
            });
        } else if storage::exists(db, &a.database, &format!("{}_CHANGES", a.table))? {
            return Err("refresh: unowned upstream journal".into());
        } else {
            // Still inspect the other inputs for broken state or scope.
            missing = true;
        }
    }
    if missing {
        return Err(InputIssue::MissingInput.into());
    }

    // One SQLite database represents a single consumer scope. Within its
    // transaction every direct read must agree with each recorded ancestor.
    let mut lineage = BTreeMap::new();
    for i in &intervals {
        for p in std::iter::once(&i.to).chain(&i.ancestors) {
            if p.address == d.address
                || lineage
                    .insert(&p.address, p)
                    .is_some_and(|other| other != p)
            {
                return Err(InputIssue::InconsistentLineage.into());
            }
        }
    }
    // A single published cut covers its ancestors. Separate cuts, including
    // mutable check-only dependencies, need the consumer's delivery contract.
    // Equal timestamps, batch numbers or declared lag cannot attest it.
    let nested = intervals.iter().any(|outer| {
        intervals
            .iter()
            .all(|other| other.to == outer.to || outer.ancestors.contains(&other.to))
    });
    let independent = active_checks + intervals.len() > 1 && (active_checks > 0 || !nested);
    if independent && !settings.coordinated {
        return Err(
            "refresh: independent inputs require TYPEQL_REFRESH_DELIVERY=coordinated".into(),
        );
    }
    let pin = fingerprint(&(
        &settings.scope,
        d,
        &previous,
        &intervals,
        checks,
        &plan.check_definitions,
        independent && settings.coordinated,
    ));
    // Bind the original observation for reporting. Later appends do not
    // move the selected cut or turn the plan into a different run.
    let pin = match available_through {
        Some(last) => fingerprint(&(pin, last)),
        None => pin,
    };
    // Both discovery and execution check the actual old and new definitions.
    // The static discovery plan does not yet know its migration decision.
    let pin = match (previous.as_ref(), d.input.as_ref(), intervals.as_slice()) {
        (Some(old), Some(source), [raw])
            if old.definition.input == d.input
                && old.definition.contract != d.contract
                && raw.from.as_ref() == Some(&raw.to) =>
        {
            transition_pin(db, settings, source, &raw.to, pin)?
        }
        _ => pin,
    };
    Ok(Discovery {
        version: VERSION,
        plan_id: plan.plan_id.clone(),
        scope: settings.scope.clone(),
        capabilities: Capabilities {
            transactions: true,
            atomic_switch: true,
            pinned_reads: true,
            consistent_inputs: true,
        },
        pin,
        now: time,
        previous,
        intervals,
        available_through,
    })
}

// A read transaction on the supplier's rollback-journal file blocks commit.
// In WAL a later supplier commit can remain invisible through our own commit.
// Require the consumer to attest an external pause for exactly this position.
fn transition_pin(
    db: &Connection,
    settings: &Settings,
    source: &Address,
    position: &Position,
    pin: String,
) -> Result<String> {
    let mode: String = db.query_row(
        &format!("PRAGMA {}.journal_mode", quote(&source.database)),
        [],
        |r| r.get(0),
    )?;
    match mode.as_str() {
        "delete" | "truncate" | "persist" => Ok(pin),
        "wal" if settings.paused_at.as_ref() == Some(position) =>
            Ok(fingerprint(&(pin, "wal", position))),
        "wal" => Err(format!(
            "refresh: changing WAL source rules requires a supplier pause at TYPEQL_REFRESH_PAUSED_AT={}",
            serde_json::to_string(position)?
        ).into()),
        _ => Err("refresh: cannot establish a stable source boundary for changing rules".into()),
    }
}

fn raw(
    db: &Connection,
    plan: &RefreshPlan,
    settings: &Settings,
    address: &Address,
    from: Option<Position>,
    time: u64,
) -> Result<(Interval, Option<u64>)> {
    let generation = fingerprint(address);
    // The supplier's numbering and immutability belong to the physical
    // stream. Only the consumed lower bound belongs to a particular target.
    let lower = from.as_ref().map_or(0, |p| p.version);
    if from.as_ref().is_some_and(|p| p.generation != generation) {
        return Err("refresh: accepted batch history unavailable".into());
    }
    // An empty interval can be a transition-contract migration. It must
    // still be empty when committing. A nonempty one pins its own endpoint.
    let bound = plan.request.discovery.as_ref();
    let selected = bound
        .and_then(|d| d.intervals.iter().find(|i| &i.to.address == address))
        .filter(|i| !i.batches.is_empty());
    let through = selected.map_or_else(
        || {
            lower
                .saturating_add(settings.max_batches)
                .min(i64::MAX as u64)
        },
        |i| i.to.version,
    );
    let window = discovery::Window {
        after: lower,
        through,
        recheck: selected.is_some(),
    };
    let prefix = storage::raw_prefix(db, &plan.definition, settings, &generation, window)?;
    let available_through = bound.map_or(prefix.available_through, |d| d.available_through);
    let to = Position {
        address: address.clone(),
        generation,
        version: prefix.through,
    };
    Ok((
        Interval {
            from,
            to,
            volume: None,
            publications: vec![],
            definition: None,
            ancestors: vec![],
            history: true,
            breaking: prefix.batches.iter().any(|b| b.breaking),
            lag: time.checked_sub(prefix.published_at),
            batches: prefix.batches,
        },
        available_through,
    ))
}

// A downstream target can lag several versions behind its ancestors. Read
// immutable receipts by exact generation and version. The current head maps
// a physical address to its owner only, never to the desired historical cut.
pub(super) fn applied_inputs(db: &Connection, r: &RefreshReceipt) -> Result<Vec<AppliedInput>> {
    let schema = quote(&r.publication.address.database);
    let mut statement = db.prepare(&format!(
        "SELECT h.target, h.address, p.receipt FROM {schema}._tq_heads h
         LEFT JOIN {schema}._tq_publications p ON p.target=h.target
             AND p.generation=? AND p.version=?
         WHERE h.address=?"
    ))?;
    let mut evidence = Vec::new();
    for position in std::iter::once(&r.publication)
        .chain(&r.positions)
        .chain(&r.ancestors)
    {
        if position.address.database != r.publication.address.database {
            continue; // raw delivery
        }
        let stored: Option<(String, String, Option<String>)> = statement
            .query_row(
                params![
                    position.generation,
                    position.version,
                    position.address.table
                ],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let unavailable = "refresh: upstream unavailable, missing applied publication";
        let Some((target, table, record)) = stored else {
            // Ordinary reads are pinned by the fingerprint of their contents.
            // Managed generations always carry a UUID.
            if position == &r.publication || uuid::Uuid::parse_str(&position.generation).is_ok() {
                return Err(unavailable.into());
            }
            continue;
        };
        let json = record.ok_or(unavailable)?;
        let saved: RefreshReceipt = serde_json::from_str(&json).map_err(|_| unavailable)?;
        if saved.publication != *position
            || saved.scope != r.scope
            || saved.version != VERSION
            || saved.definition.target != target
            || position.address.table != table
        {
            return Err(unavailable.into());
        }
        // The current writing run was already checked by checked_head.
        // Verify records and transitive inputs need their own original run.
        if position == &r.publication && r.predecessor.as_ref() != Some(position) {
            if saved != *r {
                return Err(
                    "refresh: archived publication differs from the current writing run".into(),
                );
            }
        } else {
            storage::check_publication(db, &saved)?;
        }
        evidence.push(AppliedInput {
            publication: saved.publication,
            definition: saved.definition,
            positions: saved.positions,
            read_equations: saved.read_equations,
        });
    }
    evidence.sort_by(|a, b| a.publication.cmp(&b.publication));
    Ok(evidence)
}

#[cfg(test)]
pub(super) fn managed(
    db: &Connection,
    r: RefreshReceipt,
    from: Option<Position>,
    time: u64,
) -> Result<Interval> {
    let (plan, head) =
        storage::checked_head(db, &r.publication.address, &r.scope)?.ok_or("missing test head")?;
    assert_eq!(head, r);
    managed_from_head(db, plan, r, from, time)
}

fn managed_from_head(
    db: &Connection,
    plan: RefreshPlan,
    r: RefreshReceipt,
    from: Option<Position>,
    time: u64,
) -> Result<Interval> {
    let publications = applied_inputs(db, &r)?;
    let schema = quote(&r.definition.address.database);
    let to = r.publication;
    let d = r.definition;
    let lower = from
        .as_ref()
        .filter(|p| p.generation == to.generation)
        .map_or(0, |p| p.version);
    if lower > to.version {
        return Err("refresh: upstream position regressed".into());
    }
    let (versions,expected,breaking):(u64,u64,bool) = db.query_row(&format!(
        "SELECT count(*),coalesce(sum(logical_rows),0),coalesce(max(breaking),0)
         FROM {schema}._tq_publications WHERE target=? AND generation=? AND version>? AND version<=?"),
        params![d.target,to.generation,lower,to.version],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?)))?;
    let history = from.as_ref().is_none_or(|p| p.generation == to.generation)
        && versions == to.version - lower
        && (lower == 0 || db.query_row(&format!(
            "SELECT EXISTS(SELECT 1 FROM {schema}._tq_publications WHERE target=? AND generation=? AND version=?)"),
            params![d.target,to.generation,lower],|r|r.get::<_,bool>(0))?)
        && storage::exists(
            db,
            &d.address.database,
            &format!("{}_CHANGES", d.address.table),
        )?
        && db.query_row(
            &format!(
                "SELECT count(*) FROM {} WHERE version>? AND version<=?",
                journal(&d)
            ),
            params![lower, to.version],
            |row| row.get::<_, u64>(0),
        )? == expected;
    // A recent verification is not a new source event. Propagate observed
    // input age from the actual publication, preserving unknowns.
    let lag = plan.request.discovery.and_then(|bound| {
        let elapsed = time.checked_sub(bound.now)?;
        bound
            .intervals
            .iter()
            .try_fold(0_u64, |lag, i| Some(lag.max(i.lag?)))?
            .checked_add(elapsed)
    });
    let mut ancestors = r.positions;
    ancestors.extend(r.ancestors);
    ancestors.sort();
    Ok(Interval {
        publications,
        // head() checked the complete state count in this scope. The
        // journal count above was verified separately over (from, to].
        volume: Some(typeql_protocol::refresh::InputVolume {
            scope: r.scope,
            publication: to.clone(),
            from: from.clone(),
            rows: r.counters.rows_after,
            journal_rows: (history && from.is_some()).then_some(expected),
        }),
        from,
        to,
        definition: Some(d),
        ancestors,
        history,
        breaking,
        lag,
        batches: vec![],
    })
}
