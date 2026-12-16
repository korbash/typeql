//! A refresh is an explicit read request on a published revision. Discovery
//! binds a previously proposed plan to a consumer's cut. Neither positions
//! nor the physical choice are stored in the model.
use super::{migration, transitions::Analysis, Fill};
use crate::{
    sql::{refresh_input, refresh_integrity},
    storage::Store,
    CoreError, PublishedModel,
};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::{
    Action, Address, BatchKind, Definition, Discovery, Job, ReadEquation, ReadStrategy,
    RefreshPlan, RefreshRequest, Slot, HISTORY_VERSION, VERSION,
};

mod availability;
mod definition;
mod delivery;
mod reads;
mod release;
mod reader;
pub(crate) use reader::ReadPin;
#[cfg(test)]
mod tests;
mod windows;
pub(super) use definition::copied_key_read;
use definition::{Table, Tables, Target};

type Result<T> = std::result::Result<T, CoreError>;

/// Data checks use the same published projection and role fingerprints as
/// ingestion. They have no adapter positions or mutable execution state.
pub(crate) fn history_definition(store: &Store, name: &str, dialect: &str) -> Result<Definition> {
    let tables = Tables::load_for(store, name, dialect)?;
    let definition = tables
        .target(name)?
        .resolve_for(store, dialect)?
        .definition;
    if definition.history.is_none() {
        return Err(format!("{name} has no accepted history").into());
    }
    Ok(definition)
}

impl PublishedModel {
    /// With no discovery this describes the saved formulas and independent
    /// reads. With discovery it also returns jobs for the pinned interval.
    pub fn refresh_plan(&self, request: &RefreshRequest) -> Result<RefreshPlan> {
        self.plan_refresh(request, false)
    }

    /// For an unavailable intermediate, ask the same planner for a new plan
    /// excluding derived tables. This needs its own discovery and pin.
    pub fn refresh_base_plan(&self, request: &RefreshRequest) -> Result<RefreshPlan> {
        self.plan_refresh(request, true)
    }

    fn plan_refresh(&self, request: &RefreshRequest, base_only: bool) -> Result<RefreshPlan> {
        self.with_reader(|store| {
            let tables = Tables::load_for(store, &request.target, &request.dialect)?;
            let table = tables.target(&request.target)?;
            let mut planner = Planner {
                store,
                tables: &tables,
                table,
                target: table.resolve_for(store, &request.dialect)?,
                base_only,
            };
            planner.build(request)
        })
    }
}

fn address(a: &Address) -> String {
    a.scan()
}

struct Planner<'a> {
    store: &'a Store,
    tables: &'a Tables,
    table: &'a Table,
    target: Target,
    base_only: bool,
}

#[derive(Default)]
struct Inputs {
    numeric_choices: BTreeSet<String>,
    /// Direct inputs of the chosen implementation, never all alternatives.
    reads: Vec<Address>,
    /// Integrity checks pin their own tables without advancing positions on
    /// those tables. In particular inbound and outbound FKs can coexist.
    checks: Vec<(Address, Vec<Slot>)>,
    catalogs: BTreeSet<String>,
    check_definitions: Vec<Definition>,
    equations: Vec<ReadEquation>,
    integrity: Vec<Job>,
}

impl Planner<'_> {
    fn source_baseline(
        &self,
        changes: &super::Changes,
        prior: &Definition,
    ) -> Result<migration::SourceBaseline> {
        use super::migration::PropertyBaseline;
        use crate::storage::bindings::fact;

        let mut baseline = migration::SourceBaseline {
            transitions: definition::transitions(changes, Some(prior))?,
            additions: BTreeMap::new(),
        };
        let retained: BTreeSet<_> = prior.slots.iter().map(|s| &s.name).collect();
        let mut added = self
            .target
            .expressions
            .iter()
            .filter(|(name, _, _)| !retained.contains(name))
            .peekable();
        if added.peek().is_none() {
            return Ok(baseline);
        }
        let mut fetch = self.store.fetch();
        // Prefer a concrete witness column. Membership of the stored
        // population can itself constrain a property omitted from the row.
        let observed = fact::observed_fields(
            self.target
                .expressions
                .iter()
                .filter(|(name, _, _)| retained.contains(name))
                .map(|(name, metric, _)| (Some(name.as_str()), *metric))
                .chain([(None, self.target.root)]),
            &mut fetch,
        )?;
        for (name, metric, _) in added {
            // Ask whether the property itself was observed. A new discount
            // can depend on an already observed version in its predicate.
            let field = match fact::direct_field(*metric, &mut fetch)? {
                Some(field) => Some(field),
                None => fact::conditional_field(*metric, &mut fetch)?,
            };
            let witness = if let Some(field) = field {
                observed.get(&field)
            } else {
                // A computed slot needs an actual value even if its result
                // type includes NULL. Identify the old input in diagnostics.
                let inputs = fact::observed_fields([(name.as_str(), *metric)], &mut fetch)?;
                let Some(witness) = inputs.keys().find_map(|field| observed.get(field)) else {
                    continue;
                };
                Some(witness)
            };
            let proof = match witness {
                Some(Some(column)) => PropertyBaseline::SharedWith((*column).into()),
                Some(None) => PropertyBaseline::Membership,
                None => PropertyBaseline::Independent,
            };
            baseline.additions.insert(name.clone(), proof);
        }
        Ok(baseline)
    }

    fn build(&mut self, request: &RefreshRequest) -> Result<RefreshPlan> {
        let mut proposed = request.clone();
        proposed.discovery = None;
        let mut plan = self.decision(&proposed, &[])?;
        let inputs = match self.select_inputs(&plan) {
            Ok(inputs) => inputs,
            Err(error) if request.discovery.is_some() => return Err(error),
            Err(error) => return self.blocked(plan, error),
        };
        // Inline reads have no adapter positions. Seal the exact same
        // content in discovery, in the migration decision and in receipts.
        self.target.definition.catalogs = Tables::catalogs(self.store, &inputs.catalogs)?;
        plan.definition
            .catalogs
            .clone_from(&self.target.definition.catalogs);
        if let Err(error) = self.explain(&mut plan, &inputs) {
            return self.blocked(plan, error);
        }
        let preview = finish(plan)?;
        let Some(discovery) = request.discovery.as_ref() else {
            return Ok(preview);
        };
        // Recreate the static plan here even when a client checked the
        // response. A save between discovery and execution can change a
        // formula, a chosen implementation or an integrity check.
        preview.accept_discovery(discovery)?;
        // The independent calculation must exist on this cut even for a
        // full refresh. In particular a missing old side is not a reason to
        // recommend --full when the *new* intermediate is stale. Return the
        // original choice so the caller can discover a new base-only pin.
        if preview.definition.input.is_none() {
            let mut plan = preview;
            let failure = match self.check_inputs(discovery, &request.dialect) {
                Ok(None) => None,
                Ok(Some((issue, reason))) => {
                    plan.input_issue = Some(issue);
                    Some(reason)
                }
                Err(error) if error.invalidates_data_test() => {
                    plan.request = request.clone();
                    return self.blocked(plan, error);
                }
                Err(error) => Some(error.to_string()),
            };
            if let Some(reason) = failure {
                plan.request = request.clone();
                plan.action = Action::Unavailable;
                plan.diagnostics
                    .push(format!("refresh: upstream unavailable {reason}"));
                return finish(plan);
            }
        }
        let mut plan = self.decision(request, &inputs.equations)?;
        if let Err(error) = self.explain(&mut plan, &inputs) {
            return self.blocked(plan, error);
        }
        if plan.action.executable() {
            if let Err(error) = self.jobs(&mut plan, &inputs, discovery) {
                return self.blocked(plan, error);
            }
        }
        finish(plan)
    }

    fn decision(
        &self,
        request: &RefreshRequest,
        equations: &[ReadEquation],
    ) -> Result<RefreshPlan> {
        let definition = self.target.definition.clone();
        let previous = request.discovery.as_ref().and_then(|d| d.previous.as_ref());
        let baseline = match (&self.table.representation.fill, previous) {
            (Fill::Changes(changes), Some(prior)) if definition.fact.is_some() => {
                Some(self.source_baseline(changes, &prior.definition)?)
            }
            _ => None,
        };
        let mut d = migration::decide_with_baseline(
            &definition,
            request.discovery.as_ref(),
            request.full,
            request.reset,
            equations,
            baseline.as_ref(),
        )?;
        let schema_changes = match &request.discovery {
            Some(state) => definition.schema_changes(state, &request.dialect)?,
            None => Vec::new(),
        };
        for change in &schema_changes {
            if change.decision.blocking() && d.action.executable() {
                d.action = Action::MigrationRequired;
            }
            d.diagnostics.push(change.to_string());
        }
        Ok(RefreshPlan {
            version: if definition.history.is_some() {
                HISTORY_VERSION
            } else {
                VERSION
            },
            compiler: crate::ENGINE_HASH.into(),
            plan_id: String::new(),
            request: request.clone(),
            read_strategy: ReadStrategy::Automatic,
            input_issue: None,
            potential_aliases: self.tables.potential_aliases.clone(),
            reads: definition.input.iter().cloned().collect(),
            definition,
            check_reads: vec![],
            check_definitions: vec![],
            read_equations: vec![],
            order_independent: false,
            mode: d.mode,
            action: d.action,
            schema_changes,
            jobs: vec![],
            diagnostics: d.diagnostics,
            estimates: Default::default(),
            migration: d.migration,
            schedule: d.schedule,
        })
    }

    fn blocked(&self, mut plan: RefreshPlan, error: CoreError) -> Result<RefreshPlan> {
        plan.action = match &error {
            CoreError::Limit(_) | CoreError::LocatedLimit { .. } => Action::BudgetExceeded,
            _ if error.invalidates_data_test() => return Err(error),
            _ => Action::Unavailable,
        };
        plan.jobs.clear();
        plan.diagnostics
            .push(format!("{}: {error}", self.table.representation.name));
        finish(plan)
    }

    fn select_inputs(&self, plan: &RefreshPlan) -> Result<Inputs> {
        let Some(input) = &plan.definition.input else {
            let inputs = self.sources(&plan.request.dialect)?;
            self.validate_windows(&inputs.reads)?;
            return Ok(inputs);
        };
        let (reads, mut integrity, catalogs) = self.tables.source_integrity(
            self.store,
            self.table,
            &plan.request.dialect,
            refresh_integrity::HistoryScope::Archive,
        )?;
        if let Some(rule) = plan.definition.single_row {
            integrity.push(refresh_integrity::single_row(rule, &plan.request.dialect)?);
        }
        let mut checks = vec![];
        let mut check_definitions = vec![];
        for read in reads.into_iter().collect::<BTreeSet<_>>() {
            let table = self.tables.writer(&address(&read))?;
            if matches!(table.representation.fill, Fill::Unmanaged) {
                checks.push((read, table.check_slots(self.store)?));
            } else {
                let definition =
                    self.tables
                        .source_definition(self.store, table, &plan.request.dialect)?;
                checks.push((read, definition.slots.clone()));
                check_definitions.push(definition);
            }
        }
        Ok(Inputs {
            reads: vec![input.clone()],
            checks,
            catalogs,
            check_definitions,
            integrity,
            ..Default::default()
        })
    }

    fn explain(&self, plan: &mut RefreshPlan, inputs: &Inputs) -> Result<()> {
        plan.check_reads.clone_from(&inputs.checks);
        plan.check_definitions.clone_from(&inputs.check_definitions);
        plan.read_equations.clone_from(&inputs.equations);
        plan.reads.clone_from(&inputs.reads);
        plan.reads
            .extend(inputs.checks.iter().map(|(a, _)| a.clone()));
        let breaking = plan
            .request
            .discovery
            .iter()
            .flat_map(|d| d.intervals.iter())
            .filter(|i| i.breaking)
            .map(|i| &i.to.address)
            .collect::<BTreeSet<_>>();
        let mut sources = Vec::new();
        let mut intermediates = false;
        if let Some(raw) = &plan.definition.input {
            sources.push((&self.table.representation, breaking.contains(raw)));
            if !inputs.integrity.is_empty() {
                plan.diagnostics.push(format!(
                    "{} post-delivery integrity checks ({})",
                    inputs.integrity.len(),
                    definition::digest(&inputs.integrity)?
                ));
            }
            let check = if plan.definition.history.is_some() {
                "check every part and every (ID, revision) against accepted history before adding new states, including late arrivals and Deleted"
            } else {
                "check delivery order and all transitions before comparing final rows"
            };
            plan.diagnostics.push(format!("{}: {check}", address(raw)));
            if let Some((through, available)) = plan.continuation() {
                plan.diagnostics.push(format!(
                    "{}: selected through batch {through} of {available} observed. Continue with a new run after publication",
                    address(raw)
                ));
            }
        } else {
            for read in &inputs.reads {
                let table = self.tables.writer(&address(read))?;
                intermediates |= matches!(table.representation.fill, Fill::Refresh(_));
                sources.push((&table.representation, breaking.contains(read)));
                plan.diagnostics.push(table.describe_input(self.store)?);
            }
            if intermediates {
                plan.read_strategy = ReadStrategy::Managed;
                plan.diagnostics
                    .push("refresh: using managed intermediates".into());
            }
            if self.base_only {
                plan.read_strategy = ReadStrategy::BaseOnly;
                plan.diagnostics
                    .push("refresh: recompute from independent base tables".into());
            }
        }
        let profile =
            typeql_protocol::refresh::SchemaProfile::try_from(plan.request.dialect.as_str())?;
        let mut analysis = Analysis::for_profile(self.store, sources, profile)?;
        let root = self.target.root;
        let fields = self
            .target
            .expressions
            .iter()
            .map(|(name, cell, _)| (name.as_str(), *cell));
        for (name, cell) in std::iter::once(("domain", root)).chain(fields) {
            let proof = analysis.prove(cell, root)?;
            let why = proof
                .reasons
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            plan.diagnostics.push(format!(
                "{name}: may appear={}, disappear={}, change={} ({why})",
                proof.added, proof.removed, proof.changed,
            ));
        }
        Ok(())
    }

    fn jobs(&self, plan: &mut RefreshPlan, inputs: &Inputs, state: &Discovery) -> Result<()> {
        let Fill::Changes(_) = &self.table.representation.fill else {
            return self.derived(plan, state, inputs);
        };
        if plan.action == Action::Verify {
            return Ok(());
        }
        let [raw] = state.intervals.as_slice() else {
            return Err("ingestion requires one pinned raw interval".into());
        };
        let schema = refresh_input::Schema::for_source(
            self.store,
            &self.table.binding,
            &self.table.representation,
            &plan.definition,
            &self.target.columns,
            &plan.request.dialect,
        )?;
        let history = plan.definition.history.is_some();
        // A history snapshot attests the latest states, but never replaces
        // earlier revisions. A changed condition must hold on the entire
        // archive even when the next delivery is a complete snapshot.
        if (plan.action == Action::Ingest && raw.from.is_some()
            || history && plan.action == Action::Reset && state.previous.is_some())
            && (plan.migration.transitions || !plan.migration.backfill.is_empty())
        {
            if history {
                plan.jobs.extend(refresh_input::validate_history(&schema)?);
            } else if !raw
                .batches
                .first()
                .is_some_and(|b| b.kind == BatchKind::Snapshot)
            {
                plan.jobs.extend(refresh_input::validate_state(&schema)?);
            }
        }
        if raw.batches.is_empty() {
            plan.jobs.extend(inputs.integrity.iter().cloned());
            return Ok(());
        }
        // Charge the bound metadata (including the predecessor's results)
        // once, then only the new jobs at each step. Leave room for the
        // final seal, row estimates and the saved-reply envelope.
        let mut budget = (typeql_protocol::protocol::MAX_MESSAGE_BYTES - 4096)
            .saturating_sub(typeql_protocol::engine::encode(plan)?.len());
        for (index, batch) in raw.batches.iter().enumerate() {
            crate::interrupt::check()?;
            let first = plan.jobs.len();
            // The first reset snapshot can share facts with the previous
            // generation. Subsequent batches see the last applied patch.
            let reset_from = if plan.action == Action::Reset && index == 0 {
                Some(
                    &state
                        .previous
                        .as_ref()
                        .ok_or("reset requires a predecessor")?
                        .definition,
                )
            } else {
                None
            };
            plan.jobs.extend(if history {
                refresh_input::history_ingest(&schema, batch, &raw.to.generation)?
            } else {
                refresh_input::ingest(&schema, batch, reset_from)?
            });
            // The executor applies each patch to the staged state only.
            // Check that state before attempting the next delivery.
            for mut check in inputs.integrity.clone() {
                check.id = format!("batch_{}_{}", batch.batch_id, check.id);
                plan.jobs.push(check);
            }
            charge_batch(&mut budget, &plan.jobs[first..], &raw.batches, index)?;
        }
        Ok(())
    }
}

// Never truncate the jobs of an already pinned interval. A shorter one
// needs its own discovery, including the correct lag and breaking marker.
fn charge_batch(
    budget: &mut usize,
    jobs: &[Job],
    batches: &[typeql_protocol::refresh::Batch],
    index: usize,
) -> Result<()> {
    let bytes = typeql_protocol::engine::encode(&jobs)?.len();
    *budget = budget.checked_sub(bytes).ok_or_else(|| {
        let reason = if let [single] = batches {
            format!(
                "single raw batch {} exceeds the plan size budget",
                single.batch_id
            )
        } else {
            format!(
                "raw interval exceeds the plan size budget, rediscover with at most {} batches",
                index.max(1)
            )
        };
        CoreError::Limit(reason)
    })?;
    Ok(())
}

fn finish(mut plan: RefreshPlan) -> Result<RefreshPlan> {
    plan.estimates = typeql_protocol::refresh::Estimates::for_plan(&plan);
    plan.seal();
    plan.validate()?;
    Ok(plan)
}
