//! A refresh is an explicit read request on a published revision. Discovery
//! binds a previously proposed plan to a consumer's cut. Neither positions
//! nor the physical choice are stored in the model.
use super::{migration, transitions::Analysis, Fill};
use crate::{
    sql::{refresh_input, refresh_integrity},
    storage::Store,
    CoreError, PublishedModel,
};
use std::collections::BTreeSet;
use typeql_protocol::refresh::{
    Action, Address, Definition, Discovery, Job, ReadEquation, ReadStrategy, RefreshPlan,
    RefreshRequest, HISTORY_VERSION, VERSION,
};

mod availability;
mod definition;
mod delivery;
mod reader;
mod reads;
mod release;
pub(crate) use reader::ReadPin;
#[cfg(test)]
mod tests;
mod windows;
use definition::{Table, Tables, Target};

type Result<T> = std::result::Result<T, CoreError>;

/// Data checks use the same published projection and role fingerprints as
/// ingestion. They have no adapter positions or mutable execution state.
pub(crate) fn history_definition(store: &Store, name: &str, dialect: &str) -> Result<Definition> {
    let tables = Tables::load_for(store, name, dialect)?;
    let definition = tables
        .target(name)?
        .resolve_for(store, dialect, &tables)?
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
            let (target, layout) = table.proposal_for(store, &request.dialect, &tables)?;
            let mut planner = Planner {
                store,
                tables: &tables,
                table,
                target,
                base_only,
            };
            if let Err(error) = layout {
                if request.discovery.is_some() {
                    return Err(error);
                }
                let plan = planner.decision(request, &[])?;
                return planner.blocked(plan, error);
            }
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
    catalogs: BTreeSet<String>,
    equations: Vec<ReadEquation>,
    integrity: Vec<Job>,
    current: BTreeSet<String>,
}

impl Planner<'_> {
    fn build(&mut self, request: &RefreshRequest) -> Result<RefreshPlan> {
        if self.target.definition.view && (request.dialect != "snowflake" || request.reset) {
            return Err("view requires a named Snowflake slot without reset".into());
        }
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
        let d = migration::decide(
            &definition,
            request.discovery.as_ref(),
            request.full,
            request.reset,
            equations,
        )?;
        Ok(RefreshPlan {
            view_query: None,
            view_check: None,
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
            read_equations: vec![],
            order_independent: false,
            mode: d.mode,
            action: d.action,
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
        let mut current = BTreeSet::new();
        let mut integrity = refresh_integrity::source_integrity(
            self.store,
            &self.table.binding,
            &self.table.representation,
            &plan.request.dialect,
            refresh_integrity::HistoryScope::Archive(&mut current),
        )?;
        if let Some(rule) = plan.definition.single_row {
            integrity.push(refresh_integrity::single_row(rule, &plan.request.dialect)?);
        }
        Ok(Inputs {
            reads: vec![input.clone()],
            integrity,
            current,
            ..Default::default()
        })
    }

    fn explain(&self, plan: &mut RefreshPlan, inputs: &Inputs) -> Result<()> {
        if let Some(check) = &self.target.reader_check {
            plan.diagnostics.push(format!(
                "validate read contracts on published rows ({})",
                definition::digest(check)?
            ));
        }
        plan.read_equations.clone_from(&inputs.equations);
        plan.reads.clone_from(&inputs.reads);
        if let Some(input) = plan.definition.input.as_ref().filter(|_| plan.definition.view) {
            let schema = refresh_input::Schema::for_source(
                self.store,
                &self.table.binding,
                &self.table.representation,
                &plan.definition,
                &self.target.columns,
                &plan.request.dialect,
            )?;
            let generation = typeql_protocol::refresh::fingerprint(input);
            plan.view_query = Some(refresh_input::history_view(&schema, &generation)?);
        } else if plan.definition.view {
            plan.view_query = Some(self.view_sql(plan)?);
            plan.view_check = self.target.reader_check.as_ref().map(|job| job.sql.clone());
        }
        // Inverse checks read the winning rows from the same history.
        // Its own target is not a second source position.
        if !inputs.current.is_empty() {
            let fields: Vec<_> = plan
                .definition
                .slots
                .iter()
                .filter(|s| inputs.current.contains(&s.name))
                .cloned()
                .collect();
            if fields.len() != inputs.current.len() {
                return Err("missing current lookup slot".into());
            }
            plan.check_reads
                .push((plan.definition.address.clone(), fields));
        }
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
            let check = "check every (id, revision) against accepted history, including late arrivals and Deleted";
            plan.diagnostics.push(format!("{}: {check}", address(raw)));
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
            if !plan.definition.view {
                self.derived(plan, state, inputs)?;
            }
            if plan.action.executable() && plan.action != Action::Verify {
                plan.jobs.extend(self.target.reader_check.iter().cloned());
            }
            return Ok(());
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
        // Recheck the retained states once when the contract changes.
        // On a normal delivery the accepted archive is already trusted.
        let changed = state
            .previous
            .as_ref()
            .is_some_and(|r| r.definition != plan.definition);
        if changed {
            let decoding = |d: &Definition| d.history.as_ref().map(|h| h.decoding.clone());
            let decoded = state
                .previous
                .as_ref()
                .filter(|r| decoding(&r.definition) != decoding(&plan.definition))
                .and(raw.from.as_ref())
                .map(|from| from.version);
            plan.jobs.extend(refresh_input::validate_history(&schema, decoded)?);
            if self.target.reader_check.is_some() {
                let readers = self.tables.reader_contracts(self.store, self.table)?;
                plan.jobs.extend(refresh_integrity::readers(
                    self.store,
                    &readers,
                    &plan.definition,
                    &plan.request.dialect,
                    true,
                )?);
            }
        }
        // Charge the bound metadata (including the predecessor's results)
        // once, then only the new jobs at each step. Leave room for the
        // final seal, row estimates and the saved-reply envelope.
        let mut budget = (typeql_protocol::protocol::MAX_MESSAGE_BYTES - 4096)
            .saturating_sub(typeql_protocol::engine::encode(plan)?.len());
        for index in 0..raw.batches.len() {
            crate::interrupt::check()?;
            let first = plan.jobs.len();
            let delivery = self.delivery_jobs(plan, &raw.to.generation, &raw.batches[index])?;
            plan.jobs.extend(delivery.jobs);
            charge_batch(&mut budget, &plan.jobs[first..], &raw.batches, index)?;
        }
        if changed {
            plan.jobs.extend(inputs.integrity.iter().cloned());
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
