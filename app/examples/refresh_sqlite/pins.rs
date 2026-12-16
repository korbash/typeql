//! Discovery is repeated inside the write transaction. The token covers
//! check-only dependencies too, but these never enter value lineage.
use super::*;

pub(super) fn discover(
    db: &Connection,
    plan: &RefreshPlan,
    settings: &Settings,
    time: u64,
) -> Result<(Discovery, Option<discovery::FirstSchema>)> {
    discover_with_draft(db, plan, settings, time, None)
}

pub(super) fn discover_with_draft(
    db: &Connection,
    plan: &RefreshPlan,
    settings: &Settings,
    time: u64,
    draft: Option<&discovery::states::Draft>,
) -> Result<(Discovery, Option<discovery::FirstSchema>)> {
    let d = &plan.definition;
    let (applied, previous) = storage::checked_head(db, &d.address, &settings.scope)?.unzip();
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
        if d.history.is_some() != r.definition.history.is_some() {
            return Err(
                "refresh: switching delivery protocols requires a verified history archive".into(),
            );
        }
    } else {
        if storage::exists(db, &d.address.database, &d.address.table)?
            || storage::exists(
                db,
                &d.address.database,
                &format!("{}_CHANGES", d.address.table),
            )?
            || (d.history.is_some() && !storage::uninitialized(db, d)?)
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
    let mut schemas = None;
    let mut history = None;
    let mut first_schema = None;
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
            let raw = raw(db, plan, settings, a, from, time, draft)?;
            if let Some(prior) = applied
                .as_ref()
                .filter(|_| !plan.request.reset && d.history.is_none())
            {
                storage::check_raw_position(db, prior, &raw.interval, raw.registry.as_ref())?;
            }
            intervals.push(raw.interval);
            available_through = raw.available_through;
            schemas = raw.registry;
            first_schema = raw.first_schema;
            history = raw.history;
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
                (Some(def), Some(r), true)
                    if *def == r.definition
                        || d.mode == Mode::Ingest
                            && def.same_check_layout(&r.definition, r.counters.rows_after) =>
                {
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
    if !Lineage::new(SchemaProfile::Sqlite).compatible(&d.address, &intervals, None) {
        return Err(InputIssue::InconsistentLineage.into());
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
        (Some(old), Some(_), [_]) if plan.request.reset && d.history.is_some() => {
            let [position] = old.positions.as_slice() else {
                return Err("refresh: missing previous source boundary".into());
            };
            // A new initial snapshot cannot bypass pending deliveries on
            // the old source. Validate the entire accepted prefix there too.
            if !position
                .address
                .database
                .eq_ignore_ascii_case(&settings.registry.database)
            {
                return Err(
                    "refresh: cannot verify previous source in a different database".into(),
                );
            }
            let prefix = discovery::states::discover(
                db,
                &settings.registry,
                &old.definition,
                discovery::Window {
                    after: position.version,
                    through: position.version,
                    recheck: false,
                },
            )?;
            if prefix.available_through.is_some() {
                return Err("refresh: accept pending batches before switching the source".into());
            }
            transition_pin(db, settings, &position.address, position, pin)?
        }
        (Some(old), Some(source), [raw])
            if old.definition.input == d.input
                && (old.definition.contract != d.contract
                    || old.definition.fact != d.fact
                    || old.definition.history != d.history
                    || ((d.fact.is_some() || d.history.is_some())
                        && old.definition.slots != d.slots))
                && raw.from.as_ref() == Some(&raw.to) =>
        {
            transition_pin(db, settings, source, &raw.to, pin)?
        }
        _ => pin,
    };
    let mut discovery = Discovery {
        version: plan.version,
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
        schemas,
        history,
    };
    schema_approvals::bind(settings, plan, &mut discovery)?;
    if let Some(schema) = &first_schema {
        discovery.pin = fingerprint(&(&discovery.pin, &discovery.schemas, schema));
    }
    if let Some(registry) = &discovery.history {
        discovery.pin = fingerprint(&(&discovery.pin, registry));
    }
    Ok((discovery, first_schema))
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

struct Raw {
    interval: Interval,
    available_through: Option<u64>,
    registry: Option<SchemaRegistry>,
    first_schema: Option<discovery::FirstSchema>,
    history: Option<HistoryRegistry>,
}

fn raw(
    db: &Connection,
    plan: &RefreshPlan,
    settings: &Settings,
    address: &Address,
    from: Option<Position>,
    time: u64,
    draft: Option<&discovery::states::Draft>,
) -> Result<Raw> {
    let generation = fingerprint(address);
    // The logical stream owns numbering and immutability across physical
    // formats. Only the consumed lower bound belongs to a particular target.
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
    let (mut registry, mut first_schema, mut history) = (None, None, None);
    let (batches, published_at, nanos, available) = if plan.definition.history.is_some() {
        let prefix = match draft {
            Some(draft) => discovery::states::with_draft(
                db,
                &settings.registry,
                &plan.definition,
                window,
                draft,
            )?,
            None => discovery::states::discover(db, &settings.registry, &plan.definition, window)?,
        };
        let batches = prefix.registry.summaries(address)?;
        history = Some(prefix.registry);
        (
            batches,
            prefix.published_at,
            prefix.published_at_nanos,
            prefix.available_through,
        )
    } else {
        let prefix = storage::raw_prefix(db, &plan.definition, settings, &generation, window)?;
        registry = prefix.schemas;
        first_schema = Some(prefix.first_schema);
        (
            prefix.batches,
            prefix.published_at,
            prefix.published_at_nanos,
            prefix.available_through,
        )
    };
    let available_through = bound.map_or(available, |d| d.available_through);
    let to = Position {
        address: address.clone(),
        generation,
        version: batches.last().map_or(lower, |b| b.batch_id),
    };
    let interval = Interval {
        from,
        to,
        volume: None,
        publications: vec![],
        definition: None,
        ancestors: vec![],
        history: true,
        breaking: batches.iter().any(|b| b.breaking),
        // The pinned discovery time has second precision. A fractional
        // publication in that second may still be in the future.
        lag: time
            .checked_sub(published_at)
            .filter(|seconds| *seconds != 0 || nanos == 0),
        batches,
    };
    if history.is_some() {
        storage::check_shared_states(
            db,
            &plan.definition,
            &settings.scope,
            &interval,
            available,
            selected.is_some(),
        )?;
    }
    Ok(Raw {
        interval,
        available_through,
        registry,
        first_schema,
        history,
    })
}

// A downstream target can lag several versions behind its ancestors. Read
// immutable receipts by exact generation and version. The current head maps
// a physical address to its owner only, never to the desired historical cut.
fn applied_inputs(db: &Connection, r: &RefreshReceipt) -> Result<Vec<AppliedInput>> {
    let mut evidence = BTreeMap::new();
    collect_applied_inputs(db, r, &mut evidence)?;
    Ok(evidence.into_values().collect())
}

/// All receipts in a release share one transaction and scope. Check each
/// head against its own archive even when another head already used it.
pub(super) fn collect_applied_inputs(
    db: &Connection,
    r: &RefreshReceipt,
    evidence: &mut BTreeMap<Position, AppliedInput>,
) -> Result<()> {
    let schema = quote(&r.publication.address.database);
    let mut statement = db.prepare(&format!(
        "SELECT h.target, h.address, p.receipt FROM {schema}._tq_heads h
         LEFT JOIN {schema}._tq_publications p ON p.target=h.target
             AND p.generation=? AND p.version=?
         WHERE h.address=?"
    ))?;
    for position in std::iter::once(&r.publication)
        .chain(&r.positions)
        .chain(&r.ancestors)
    {
        if position.address.database != r.publication.address.database {
            continue; // raw delivery
        }
        if position != &r.publication && evidence.contains_key(position) {
            continue;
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
            || saved.validate_history_evidence().is_err()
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
        evidence.insert(
            position.clone(),
            AppliedInput {
                publication: saved.publication,
                definition: saved.definition,
                positions: saved.positions,
                read_equations: saved.read_equations,
                order_independent: saved.order_independent,
            },
        );
    }
    Ok(())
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
