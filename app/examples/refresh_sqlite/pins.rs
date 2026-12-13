//! Discovery is repeated inside the write transaction. The token covers
//! check-only dependencies too, but these never enter value lineage.
use super::*;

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
            let hash = if let Some(r) = head {
                Some(fingerprint(&r.publication))
            } else if exists {
                Some(discovery::table_fingerprint(db, a)?)
            } else {
                None
            };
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
    let pin = fingerprint(&(&settings.scope, d, &previous, &intervals, checks));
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
    let accepted = if let Some(lower) = &from {
        let batches = storage::accepted(db, d, &generation)?;
        if lower.generation != generation || batches.len() as u64 != lower.version {
            return Err("refresh: accepted batch history unavailable".into());
        }
        batches
    } else {
        vec![]
    };
    let batches = discovery::discover(db, &settings.registry, d, &accepted)?;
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
        definition: None,
        ancestors: vec![],
        history: true,
        breaking: batches.iter().any(|b| b.breaking),
        lag: Some(time.saturating_sub(last.published_at)),
        batches,
    })
}

pub(super) fn managed(
    db: &Connection,
    r: RefreshReceipt,
    from: Option<Position>,
    time: u64,
) -> Result<Interval> {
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
        let elapsed = time.saturating_sub(bound.now);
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
