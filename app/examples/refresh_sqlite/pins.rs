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
    same_rules == *applied
}

pub(super) fn discover(
    db: &Connection,
    plan: &RefreshPlan,
    settings: &Settings,
    time: u64,
) -> Result<Discovery> {
    let d = &plan.definition;
    let previous = storage::head(db, &d.address, &settings.scope)?;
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
    let mut checks = Vec::new();
    let mut active_checks = 0_usize;
    let mut aliases = BTreeSet::new();
    for a in &plan.reads {
        let from = previous
            .as_ref()
            .and_then(|r| r.positions.iter().find(|p| &p.address == a))
            .cloned();
        if d.input.as_ref() == Some(a) {
            intervals.push(raw(db, d, settings, a, from, time)?);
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
        let head = storage::head(db, a, &settings.scope)?;
        let exists = storage::exists(db, &a.database, &a.table)?;
        if plan.check_reads.iter().any(|(check, _)| check == a) {
            let expected = plan.check_definitions.iter().find(|d| d.address == *a);
            let hash = match (expected, head, exists) {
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
        } else if let Some(r) = head {
            intervals.push(managed(db, r, from, time)?);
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
        } else {
            return Err("refresh: upstream unavailable".into());
        }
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
                return Err("refresh: upstream unavailable, inconsistent lineage".into());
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
    })
}

fn raw(
    db: &Connection,
    d: &Definition,
    settings: &Settings,
    address: &Address,
    from: Option<Position>,
    time: u64,
) -> Result<Interval> {
    let generation = fingerprint(address);
    // The supplier's numbering and immutability belong to the physical
    // stream. Only the consumed lower bound belongs to a particular target.
    let mut accepted = storage::accepted(db, d, &settings.scope, &generation)?;
    let lower = from.as_ref().map_or(0, |p| p.version);
    if from.as_ref().is_some_and(|p| p.generation != generation) || lower > accepted.len() as u64 {
        return Err("refresh: accepted batch history unavailable".into());
    }
    let pending = discovery::discover(db, &settings.registry, d, &accepted)?;
    let mut batches = accepted.split_off(usize::try_from(lower)?);
    batches.extend(pending);
    let last = batches
        .last()
        .or_else(|| accepted.last())
        .ok_or("registry: missing initial snapshot")?;
    let to = Position {
        address: address.clone(),
        generation,
        version: last.batch_id,
    };
    Ok(Interval {
        from,
        to,
        volume: None,
        publications: vec![],
        definition: None,
        ancestors: vec![],
        history: true,
        breaking: batches.iter().any(|b| b.breaking),
        lag: time.checked_sub(last.published_at),
        batches,
    })
}

// A downstream target can lag several versions behind its ancestors. Read
// immutable receipts by exact generation and version. The current head maps
// a physical address to its owner only, never to the desired historical cut.
fn applied_inputs(db: &Connection, r: &RefreshReceipt) -> Result<Vec<AppliedInput>> {
    let schema = quote(&r.publication.address.database);
    let mut statement = db.prepare(&format!(
        "SELECT p.receipt FROM {schema}._tq_heads h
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
        let stored: Option<Option<String>> = statement
            .query_row(
                params![
                    position.generation,
                    position.version,
                    position.address.table
                ],
                |row| row.get(0),
            )
            .optional()?;
        let unavailable = "refresh: upstream unavailable, missing applied publication";
        let Some(record) = stored else {
            // Ordinary reads are pinned by the fingerprint of their contents.
            // Managed generations always carry a UUID.
            if position == &r.publication || uuid::Uuid::parse_str(&position.generation).is_ok() {
                return Err(unavailable.into());
            }
            continue;
        };
        let json = record.ok_or(unavailable)?;
        let saved: RefreshReceipt = serde_json::from_str(&json).map_err(|_| unavailable)?;
        if saved.publication != *position || saved.scope != r.scope || saved.version != VERSION {
            return Err(unavailable.into());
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

pub(super) fn managed(
    db: &Connection,
    r: RefreshReceipt,
    from: Option<Position>,
    time: u64,
) -> Result<Interval> {
    let publications = applied_inputs(db, &r)?;
    let to = r.publication;
    let d = r.definition;
    let lower = from
        .as_ref()
        .filter(|p| p.generation == to.generation)
        .map_or(0, |p| p.version);
    if lower > to.version {
        return Err("refresh: upstream position regressed".into());
    }
    let schema = quote(&d.address.database);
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
    let saved: String = db.query_row(
        &format!("SELECT plan FROM {schema}._tq_runs WHERE plan_id=?"),
        [&r.plan_id],
        |row| row.get(0),
    )?;
    let plan: RefreshPlan = serde_json::from_str(&saved)?;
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
