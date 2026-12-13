//! Plan against the last committed receipt. There is deliberately no local
//! history of model edits, attempted migrations or attempted refreshes here.
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::{
    Action, Address, BatchKind, Definition, Discovery, Migration, Mode, ReadEquation,
    RefreshReceipt, Schedule,
};

#[derive(Debug)]
pub struct Decision {
    pub mode: Mode,
    pub action: Action,
    pub diagnostics: Vec<String>,
    pub migration: Migration,
    pub schedule: Option<Schedule>,
}

impl Decision {
    fn select(&mut self, action: Action, reason: impl Into<String>) {
        self.action = action;
        self.diagnostics.push(reason.into());
    }
}

/// The caller must first bind discovery to the static plan via
/// `accept_discovery`. That checks the scope, read set, predecessor, common
/// ancestors at the new cut, and continuity of every raw batch interval.
pub fn decide(
    definition: &Definition,
    state: Option<&Discovery>,
    full: bool,
    reset: bool,
    equations: &[ReadEquation],
) -> Result<Decision, String> {
    let source = definition.mode == Mode::Ingest;
    if source && full {
        return Err("--full requires a derived target".into());
    }
    if !source && reset {
        return Err("--reset requires a changes source and a new input address".into());
    }
    let mode = if full { Mode::Full } else { definition.mode };
    let mut plan = Decision {
        mode,
        action: match mode {
            Mode::Ingest if reset => Action::Reset,
            Mode::Ingest => Action::Ingest,
            Mode::Full => Action::Full,
            Mode::Incremental => Action::Incremental,
        },
        diagnostics: Vec::new(),
        migration: Migration::default(),
        schedule: None,
    };
    let Some(state) = state else {
        return Ok(plan);
    };
    plan.schedule = Some(schedule(definition, state)?);
    let caps = &state.capabilities;
    if !caps.pinned_reads || !caps.consistent_inputs {
        plan.select(
            Action::Unavailable,
            "executor cannot pin a consistent cut of all inputs",
        );
    } else if !caps.transactions && !caps.atomic_switch {
        plan.select(
            Action::Unavailable,
            "executor cannot publish the state, journal and receipt atomically",
        );
    } else if let Some(previous) = &state.previous {
        let old = &previous.definition;
        if old.target != definition.target
            || old.address != definition.address
            || (old.mode == Mode::Ingest) != source
        {
            plan.select(
                Action::MigrationRequired,
                "publication key, physical address or writer changed; migrate the target explicitly",
            );
            return Ok(plan);
        }
        compare(&mut plan, old, definition);
        if source {
            ingest(&mut plan, state, Some(old), definition, reset);
        } else {
            derived(&mut plan, state, previous, definition, full, equations);
        }
    } else if source {
        ingest(&mut plan, state, None, definition, reset);
    } else {
        plan.mode = Mode::Full;
        plan.select(
            Action::Initial,
            "initial full population without a previous publication",
        );
    }
    Ok(plan)
}

fn schedule(definition: &Definition, state: &Discovery) -> Result<Schedule, String> {
    let deadline = match (definition.every, &state.previous) {
        (None, _) => None,
        (Some(0), _) => return Err("every must be positive".into()),
        (Some(_), None) => Some(state.now),
        (Some(interval), Some(previous)) => Some(
            previous
                .completed_at
                .checked_add(interval)
                .ok_or("refresh deadline overflow")?,
        ),
    };
    // A single unknown lag makes the combined lag unknown. Neither the local
    // schedule nor the declared maximum is an observation of the input lag.
    let lag = state
        .intervals
        .iter()
        .try_fold(0, |worst, input| input.lag.map(|lag| worst.max(lag)));
    Ok(Schedule {
        deadline,
        due: deadline.is_some_and(|at| state.now >= at),
        overdue: deadline.is_some_and(|at| state.now > at),
        lag,
    })
}

fn compare(plan: &mut Decision, old: &Definition, new: &Definition) {
    let migration = &mut plan.migration;
    let catalog_changed = old.catalogs != new.catalogs;
    // Both endpoints of the SQL plan would inline today's catalog. On a
    // derived table, compare every new value to the actual published row
    // and include the previously published keys to detect removals.
    let recheck = catalog_changed && new.mode != Mode::Ingest;
    let mut slots: BTreeMap<_, _> = old.slots.iter().map(|slot| (&slot.name, slot)).collect();
    if old.key != new.key {
        migration.incompatible.push("row key layout changed".into());
    }
    for slot in &new.slots {
        let name = &slot.name;
        let Some(applied) = slots.remove(name) else {
            migration.added.push(name.clone());
            migration.backfill.push(name.clone());
            continue;
        };
        if applied.ty != slot.ty || applied.nullable != slot.nullable {
            migration
                .incompatible
                .push(format!("{name}: physical type or nullability changed"));
        }
        if applied.formula != slot.formula || (recheck && !new.key.contains(name)) {
            if new.key.contains(name) {
                migration
                    .incompatible
                    .push(format!("{name}: key identity is no longer proven"));
            } else {
                migration.backfill.push(name.clone());
            }
        }
    }
    for name in slots.keys() {
        migration.incompatible.push(format!(
            "{name}: column removed or renamed without a mapping"
        ));
    }
    migration.membership = old.domain != new.domain || recheck;
    migration.transitions = old.contract != new.contract;
    if catalog_changed {
        plan.diagnostics.push(if recheck {
            "inline catalog changed, compare membership and every computed slot".into()
        } else {
            "reference catalog changed, check the current source against its new contents".into()
        });
    }
    if migration.membership {
        plan.diagnostics
            .push("recheck membership on the union of the old and new domains".into());
    }
    if !migration.backfill.is_empty() {
        plan.diagnostics.push(format!(
            "backfill new or changed slots on the new domain: {}",
            migration.backfill.join(", ")
        ));
    }
    if migration.transitions {
        plan.diagnostics.push(
            "validate current state before switching transition rules and rederive future assumptions"
                .into(),
        );
    }
    if old.every != new.every {
        plan.diagnostics
            .push("recalculate deadline from last successful completion".into());
    }
    if old.max_lag != new.max_lag || old.mode != new.mode {
        plan.diagnostics
            .push("revalidate read eligibility and execution settings".into());
    }
    plan.diagnostics
        .extend(migration.incompatible.iter().cloned());
}

fn ingest(
    plan: &mut Decision,
    state: &Discovery,
    old: Option<&Definition>,
    new: &Definition,
    reset: bool,
) {
    let [input] = state.intervals.as_slice() else {
        plan.select(Action::Unavailable, "expected exactly one raw input");
        return;
    };
    if new.input.as_ref() != Some(&input.to.address) {
        plan.select(
            Action::Unavailable,
            "raw input does not match the declared source",
        );
        return;
    }
    let moved = old.is_some_and(|old| old.input != new.input);
    let new_snapshot = input.from.is_none()
        && input
            .batches
            .first()
            .is_some_and(|batch| batch.batch_id == 1 && batch.kind == BatchKind::Snapshot);
    if reset && !moved {
        plan.select(
            Action::MigrationRequired,
            "--reset requires a previous publication and a new raw input address",
        );
    } else if reset && new_snapshot {
        plan.select(
            Action::Reset,
            "start a new generation from a confirmed snapshot without revalidating previous events",
        );
    } else if moved {
        plan.select(
            Action::MigrationRequired,
            "new raw input requires --reset and a confirmed initial snapshot",
        );
    } else if old.is_none() {
        if !new_snapshot {
            plan.select(
                Action::Unavailable,
                "waiting for a confirmed initial snapshot",
            );
        }
    } else if input
        .from
        .as_ref()
        .is_none_or(|from| from.generation != input.to.generation)
        || !plan.migration.incompatible.is_empty()
        || !plan.migration.backfill.is_empty()
        || plan.migration.membership
    {
        plan.select(
            Action::MigrationRequired,
            "raw history is incompatible, supply a new input address and snapshot with --reset",
        );
    } else if !input.history && !input.batches.is_empty() {
        plan.select(
            Action::Unavailable,
            "missing raw history, recover from a snapshot at a new input address with --reset",
        );
    } else if old.is_some_and(|applied| !new.accepts_source_baseline(applied, input)) {
        plan.select(
            Action::MigrationRequired,
            "legacy SQLite numeric source requires a confirmed snapshot as its next delivery. \
             If a delta is already pending, use --reset with a snapshot at a new raw input address",
        );
    } else if plan.migration.transitions && !input.batches.is_empty() {
        plan.select(
            Action::MigrationRequired,
            "finish pending batches under the applied contract before changing transition rules",
        );
    } else if old == Some(new) && input.batches.is_empty() {
        plan.select(Action::Verify, "no pending batches or definition changes");
    }
}

fn derived(
    plan: &mut Decision,
    state: &Discovery,
    previous: &RefreshReceipt,
    new: &Definition,
    full: bool,
    equations: &[ReadEquation],
) {
    let mut generation_changed = !plan.migration.incompatible.is_empty();
    let coverage_changed = previous.positions.len() != state.intervals.len()
        || state.intervals.iter().any(|input| input.from.is_none());
    // Missing history on one of several inputs is a question for the
    // physical projections of individual slots, not a target-wide veto.
    let mut comparable = false;
    let mut advanced = false;
    let before: BTreeMap<_, _> = previous
        .positions
        .iter()
        .chain(&previous.ancestors)
        .map(|position| (&position.address, position))
        .collect();
    for input in &state.intervals {
        let unchanged = input.from.as_ref() == Some(&input.to);
        // The applied recipes distinguish ordinary snapshots from managed
        // publications and raw deliveries. A changed snapshot hash behind
        // a publication is already covered by that publication's journal.
        // Leave unclassified ancestors subject to generation checks.
        let mut ordinary = input
            .publications
            .iter()
            .filter(|applied| applied.definition.input.is_none())
            .flat_map(|applied| applied.positions.iter().map(|p| &p.address))
            .collect::<BTreeSet<_>>();
        for applied in &input.publications {
            ordinary.remove(&applied.publication.address);
            if let Some(raw) = &applied.definition.input {
                ordinary.remove(raw);
            }
        }
        if input.definition.is_none() {
            ordinary.insert(&input.to.address);
        }
        for position in std::iter::once(&input.to).chain(&input.ancestors) {
            let Some(&prior) = before.get(&position.address) else {
                continue;
            };
            if unchanged && prior != position {
                plan.select(
                    Action::Unavailable,
                    "lineage changed for an unchanged input publication",
                );
                return;
            }
            if prior.generation != position.generation {
                generation_changed |= !ordinary.contains(&position.address);
            } else if prior.version > position.version {
                plan.select(
                    Action::Unavailable,
                    format!(
                        "{}: selected cut predates the applied input",
                        position.address.table
                    ),
                );
                return;
            }
        }
        advanced |= !unchanged;
        comparable |= unchanged || input.history && input.definition.is_some();
    }
    // The ancestry of a pinned publication is immutable. A new cut can
    // legitimately add or drop ancestors only if at least one read changed.
    if !advanced && previous.positions.len() == state.intervals.len() {
        let current: BTreeSet<_> = state
            .intervals
            .iter()
            .flat_map(|input| std::iter::once(&input.to).chain(&input.ancestors))
            .collect();
        if current.len() != before.len() || before.values().any(|p| !current.contains(p)) {
            plan.select(
                Action::Unavailable,
                "lineage changed for unchanged input publications",
            );
            return;
        }
    }
    let incompatible = incompatible_reads(&previous.read_equations, equations);
    if generation_changed {
        if full {
            plan.select(
                Action::Reset,
                "rebuild in a new generation because old and new identities cannot be matched",
            );
        } else {
            plan.select(
                Action::FullRequired,
                "incompatible layout or generation change, use --full to establish a new generation",
            );
        }
    } else if previous.definition.refresh_semantics != new.refresh_semantics {
        plan.select(
            if plan.mode == Mode::Full {
                Action::Full
            } else {
                Action::FullRequired
            },
            "refresh semantics changed, use --full to compare an independent result with the published target",
        );
    } else if coverage_changed || advanced && !comparable {
        plan.select(
            if plan.mode == Mode::Full {
                Action::Full
            } else {
                Action::FullRequired
            },
            "missing history or changed input coverage requires a full comparison",
        );
    } else if !incompatible.is_empty() {
        // A managed upstream may have published a new filter or aggregate
        // together with the consumer's definition change. Never apply the
        // new equations to old rows. Compare the new domain and all its
        // values with the consumer's own last publication by its proven key.
        if plan.mode == Mode::Incremental
            && (plan.migration.membership || !plan.migration.backfill.is_empty())
            && incompatible.iter().all(|address| {
                let columns = |reads: &[ReadEquation]| {
                    reads
                        .iter()
                        .filter(|eq| &eq.address == *address)
                        .map(|eq| eq.columns.clone())
                        .collect::<BTreeSet<_>>()
                };
                let applied = columns(&previous.read_equations);
                !applied.is_empty()
                    && applied == columns(equations)
                    && state.intervals.iter().any(|input| {
                        &input.to.address == *address
                            && input.definition.is_some()
                            && input.history
                            && input.from.as_ref().is_some_and(|prior| {
                                prior.generation == input.to.generation
                                    && prior.version < input.to.version
                            })
                    })
            })
        {
            plan.migration.membership = true;
            plan.migration.backfill = new
                .slots
                .iter()
                .map(|slot| &slot.name)
                .filter(|name| !new.key.contains(name))
                .cloned()
                .collect();
            plan.diagnostics.push(
                "managed input equations advanced with the target definition, recheck membership and backfill all non-key slots".into(),
            );
            return;
        }
        plan.select(
            if plan.mode == Mode::Full {
                Action::Full
            } else {
                Action::FullRequired
            },
            "input equations or recovered identity changed, use --full to compare the new result to the published target",
        );
    } else if !advanced && new == &previous.definition && !full {
        plan.select(
            Action::Verify,
            "unchanged inputs and definition, record successful verification only",
        );
    }
}

/// Positions identify physical states. To re-evaluate both endpoints with
/// today's equations we must also prove that the *interpretation* of the
/// columns we use is unchanged. Check both directions: the old calculation
/// may have depended on a different physical path.
pub(super) fn compatible_reads(old: &[ReadEquation], new: &[ReadEquation]) -> bool {
    incompatible_reads(old, new).is_empty()
}

fn incompatible_reads<'a>(
    old: &'a [ReadEquation],
    new: &'a [ReadEquation],
) -> BTreeSet<&'a Address> {
    fn exact(eq: &ReadEquation) -> (&Address, &str, &str, &[String]) {
        (&eq.address, &eq.formula, &eq.fingerprint, &eq.columns)
    }
    let before = old.iter().map(exact).collect::<BTreeSet<_>>();
    let after = new.iter().map(exact).collect::<BTreeSet<_>>();
    let mut changed = old
        .iter()
        .filter(|eq| eq.used && !after.contains(&exact(eq)))
        .map(|eq| &eq.address)
        .collect::<BTreeSet<_>>();
    let old_columns = old
        .iter()
        .flat_map(|eq| eq.columns.iter().map(move |name| (&eq.address, name)))
        .collect::<BTreeSet<_>>();
    let surviving = old
        .iter()
        .filter(|eq| after.contains(&exact(eq)))
        .map(|eq| (&eq.address, &eq.formula, &eq.fingerprint))
        .collect::<BTreeSet<_>>();
    for eq in new.iter().filter(|eq| eq.used) {
        if before.contains(&exact(eq)) {
            continue;
        }
        // The only new column readable on the old side is an additional
        // direct copy of an existing typed slot. Its old value comes from
        // that slot, including NULL. An existing name rebound to a different
        // formula is never such a copy. Ordinary left expressions include
        // their exact physical inputs in the fingerprint.
        if let [column] = eq.columns.as_slice() {
            if !old_columns.contains(&(&eq.address, column))
                && surviving.contains(&(&eq.address, &eq.formula, &eq.fingerprint))
            {
                continue;
            }
        }
        changed.insert(&eq.address);
    }
    changed
}

#[cfg(test)]
mod tests;
