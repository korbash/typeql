//! An automatic recovery is one compatible group of reads, e.g. tables
//! sharing an identity, or a complete partition. Never mix groups in one
//! population. The existing choice pass still decides the reads within it.
mod independent;
use super::materializations::{Decision, Decisions, Mode};
use super::reuse::Plan;
use super::scope::RowsId;
use super::{
    context::{Alternatives, ChoiceKey},
    Attempt, Failure, Planner, Request, Result, Store, Value,
};
use crate::storage::{bindings::Recovery, CellId};
use std::collections::{BTreeMap, BTreeSet};

type Core<T> = std::result::Result<T, crate::CoreError>;

struct Group {
    population: String,
    index: usize,
    physical: Vec<String>,
    compute: bool,
}

// Check-only. Keep a single result plan, and intern its per-population
// decisions. A population inspected but never demanded adds no variant.
#[derive(Default)]
struct Checked {
    variants: BTreeMap<String, BTreeMap<(String, Decision), usize>>,
    successful: BTreeSet<Vec<(String, usize)>>,
    chosen: Option<(Plan, Vec<String>)>,
}

impl Checked {
    fn accept(&mut self, probe: Probe, plan: Plan, wanted: usize) {
        let mut path = Vec::new();
        for (population, binding, decision) in probe.records {
            let variants = self.variants.entry(population.clone()).or_default();
            let next = variants.len();
            let index = *variants.entry((binding, decision)).or_insert(next);
            path.push((population, index));
        }
        let number = self.successful.len();
        if self.successful.insert(path.clone()) && (number == wanted || self.chosen.is_none()) {
            self.chosen = Some((plan, path.into_iter().map(|(key, _)| key).collect()));
        }
    }

    fn finish(self, forced: bool) -> Option<Plan> {
        let (mut plan, populations) = self.chosen?;
        let mut product = 1usize;
        for (choice, population) in plan.materializations.iter_mut().zip(populations) {
            choice.forced = forced;
            choice.alternatives = self.variants[&population].len();
            product = product.saturating_mul(choice.alternatives);
        }
        // References can couple choices, e.g. one group demands a key
        // absent from another. In that case the check has one joint radix.
        if product != self.successful.len() {
            for (i, choice) in plan.materializations.iter_mut().enumerate() {
                choice.alternatives = if i == 0 { self.successful.len() } else { 1 };
            }
        }
        plan.materializations
            .retain(|choice| choice.approximate || choice.alternatives > 1);
        Some(plan)
    }
}

#[derive(Default)]
struct Probe {
    records: Vec<(String, String, Decision)>,
    variants: usize,
}

#[derive(Default)]
pub(crate) struct QueryRecoveries {
    // All accesses, including re-reads by binding, see the same read indices.
    selected: BTreeMap<String, Option<String>>,
    records: BTreeMap<String, Recovery>,
    // Only populations with an alternative enter the retry stack.
    choices: Vec<Group>,
    probe: Probe,
    decoding: BTreeSet<CellId>,
    failed_recipe: Option<CellId>,
    excluded: BTreeSet<CellId>,
    reference_inputs: Option<std::sync::Arc<BTreeSet<String>>>,
}

impl Attempt<'_> {
    pub(super) fn recovery(&self, population: &str) -> Core<Option<(String, Recovery)>> {
        if let Some(record) = self.recoveries.borrow().selected(population) {
            return Ok(record);
        }
        let store = self.store();
        let mut eligible = Vec::new();
        for (binding, recovery) in store.recovery_candidates(population, false)? {
            let (record, excluded) = store.recovery_for_lag(recovery, store.query_max_lag)?;
            self.excluded_lag(excluded);
            if let Some(record) = record {
                eligible.push((binding, record));
            }
        }
        self.recoveries
            .borrow_mut()
            .choose(self, population, eligible)
    }

    pub(super) fn rebuild(&self) {
        let mut query = self.recoveries.borrow_mut();
        query.selected.clear();
        query.records.clear();
        query.probe = Probe::default();
        query.failed_recipe = None;
    }
}

impl QueryRecoveries {
    fn selected(&self, population: &str) -> Option<Option<(String, Recovery)>> {
        Some(
            self.selected
                .get(population)?
                .as_ref()
                .map(|binding| (binding.clone(), self.records[binding].clone())),
        )
    }

    pub(super) fn record(&self, binding: &str) -> Option<Recovery> {
        self.records.get(binding).cloned()
    }

    fn choose(
        &mut self,
        context: &Attempt<'_>,
        population: &str,
        mut eligible: Vec<(String, Recovery)>,
    ) -> Core<Option<(String, Recovery)>> {
        let store = context.store();
        if let Some(inputs) = &self.reference_inputs {
            independent::restrict(&mut eligible, inputs);
        }
        // A stored filter or image can be incomplete for this request.
        // Its logical computation is still an alternative.
        let compute = if let Some((_, record)) = eligible.first() {
            let target = record.target.cell(store)?;
            crate::semantic_plan::source::for_cell(&target, &mut store.fetch())?
                .nominal_domain()
                .is_none_or(|domain| {
                    use crate::semantic_plan::{identity::BuiltinKind, Type};
                    *domain == Type::builtin(BuiltinKind::Unit)
                })
        } else {
            false
        };
        let count = eligible.len() + usize::from(compute);
        let names = || {
            eligible
                .iter()
                .map(|(name, _)| name.clone())
                .collect::<Vec<_>>()
        };
        let index = if count > 0 && context.compare_suppliers() {
            context.choose(
                ChoiceKey::Group(population.into()),
                Alternatives::Groups(names(), compute),
            )?
        } else {
            if let Some(i) = self
                .choices
                .iter()
                .position(|choice| choice.population == population)
            {
                let choice = &self.choices[i];
                if choice.compute == compute && choice.physical == names() {
                    return self.select(store, population, eligible, choice.index);
                }
                self.choices.truncate(i);
            }
            if count > 1 {
                self.choices.push(Group {
                    population: population.into(),
                    index: 0,
                    physical: names(),
                    compute,
                });
            }
            0
        };
        self.select(store, population, eligible, index)
    }

    fn select(
        &mut self,
        store: &Store,
        population: &str,
        mut eligible: Vec<(String, Recovery)>,
        index: usize,
    ) -> Core<Option<(String, Recovery)>> {
        if index >= eligible.len() {
            self.selected.insert(population.into(), None);
            return Ok(None);
        }
        let (binding, mut record) = eligible.swap_remove(index);
        if !self.excluded.is_empty() {
            let available = |cell: &Option<crate::storage::bindings::BindingCell>| -> Core<bool> {
                crate::interrupt::planning_charge(1)?;
                Ok(match cell {
                    Some(cell) => !self.excluded.contains(&cell.cell(store)?),
                    None => true,
                })
            };
            for read in &mut record.reads {
                let mut fields = Vec::new();
                for field in std::mem::take(&mut read.fields) {
                    if field.field == record.identity
                        || record.fact_value.iter().any(|key| key.field == field.field)
                        || available(&field.cell)?
                    {
                        fields.push(field);
                    }
                }
                read.fields = fields;
            }
            for stored in &mut record.stored {
                if !available(&stored.cell)? {
                    stored.read = None;
                    stored.cell = None;
                }
            }
        }
        self.selected
            .insert(population.into(), Some(binding.clone()));
        self.records.insert(binding.clone(), record.clone());
        Ok(Some((binding, record)))
    }

    pub(super) fn probe(&mut self, decisions: &Decisions) {
        let population = self
            .selected
            .iter()
            .filter_map(|(key, binding)| Some((binding.as_ref()?, key)))
            .collect::<BTreeMap<_, _>>();
        self.probe = Probe {
            records: decisions
                .records
                .iter()
                .map(|(binding, decision)| {
                    (
                        population[binding].clone(),
                        binding.clone(),
                        decision.clone(),
                    )
                })
                .collect(),
            variants: decisions.explained.iter().fold(1usize, |n, choice| {
                n.saturating_mul(choice.alternatives.max(1))
            }),
        };
    }

    fn retry(&mut self, successful: bool) -> bool {
        if successful {
            self.failed_recipe = None;
        }
        self.selected.clear();
        self.records.clear();
        // Another recipe in the same group may decode a reference by a
        // different key, or the formula can be computed without this read.
        if self
            .failed_recipe
            .take()
            .is_some_and(|id| self.excluded.insert(id))
        {
            return true;
        }
        self.excluded.clear();
        while let Some(mut choice) = self.choices.pop() {
            // Computing a derived set is a fallback. Only physical groups
            // become additional choices after a successful translation.
            choice.index += 1;
            if choice.index < choice.physical.len()
                || (!successful && choice.compute && choice.index == choice.physical.len())
            {
                self.choices.push(choice);
                return true;
            }
        }
        false
    }

    pub(super) fn plan(
        request: Request<'_>,
        mut attempt: impl FnMut(&Attempt<'_>, Mode) -> Result<Plan>,
    ) -> Result<Plan> {
        let mut context = Attempt::new(request, None);
        let Mode { forced, every } = request.mode;
        let mut direct = every;
        let mut checked = Checked::default();
        let mut first = None;
        let mut local = 0usize;
        let mut successful = false;
        let mut variants = 1;
        loop {
            // With one physical group per population, decide_all already
            // counts the alternatives and decodes the caller's mixed radix.
            let mode = if direct {
                Mode { forced, every }
            } else {
                Mode {
                    forced: (forced.is_some() || local != 0).then_some(local),
                    every,
                }
            };
            if local != 0 {
                context.rebuild();
            }
            // Probe plans are independent DAGs. Release each temporary
            // interner while measuring work across attempts.
            let result = if every {
                crate::sql::relation::with_interning(|| attempt(&context, mode))
            } else {
                attempt(&context, mode)
            };
            let query = context.recoveries.get_mut();
            if direct {
                direct = false;
                match result {
                    Ok(mut plan) if query.choices.iter().all(|group| group.physical.len() <= 1) => {
                        plan.materializations
                            .retain(|choice| choice.approximate || choice.alternatives > 1);
                        return Ok(plan);
                    }
                    // A nonzero global index is not the first local choice.
                    // Restart in canonical order, including choices discovered
                    // by late reads. Never retry a compiler or resource error.
                    Ok(_) | Err(Failure::NoStorage { .. } | Failure::Unsupported(..))
                        if forced.is_some_and(|k| k != 0) =>
                    {
                        *query = Self::default();
                        crate::interrupt::planning_charge(1)?;
                        continue;
                    }
                    _ => {}
                }
            }
            let probe = std::mem::take(&mut query.probe);
            // A forced choice can discover a dependency on another set.
            variants = variants.max(probe.variants);
            match result {
                Ok(plan) if every => {
                    successful = true;
                    checked.accept(probe, plan, forced.unwrap_or(0));
                }
                Err(error @ (Failure::NoStorage { .. } | Failure::Unsupported(..))) => {
                    first.get_or_insert(error);
                }
                result => return result,
            }
            crate::interrupt::planning_charge(1)?;
            // Each compatible group has its own mixed radix. Only a
            // complete plan consumes an index of the external check.
            local += 1;
            if local >= variants {
                if !query.retry(successful) {
                    return checked
                        .finish(forced.is_some())
                        .ok_or_else(|| first.unwrap());
                }
                local = 0;
                variants = 1;
                successful = false;
            }
        }
    }
}

impl Planner<'_> {
    /// Record a missing premise only when an actual recipe reads it.
    /// A stored composition may bypass its intermediate references entirely.
    pub(super) fn decode(&mut self, cell: &CellId, rows: RowsId) -> Result<Value> {
        {
            let mut query = self.attempt.recoveries.borrow_mut();
            if !query.decoding.insert(*cell) {
                return Err(cyclic_recovery());
            }
        }
        let result = self.cell(cell, rows);
        {
            let mut query = self.attempt.recoveries.borrow_mut();
            query.decoding.remove(cell);
            if matches!(result, Err(Failure::NoStorage { .. })) {
                query.failed_recipe.get_or_insert(*cell);
            }
        }
        result
    }
}

pub(super) fn cyclic_recovery() -> Failure {
    Failure::NoStorage {
        message: "cyclic recovery through inverse keys".into(),
        population: String::new(),
        definition: None,
    }
}

pub(super) fn storage_message(store: &Store, subject: &str) -> String {
    let mut message = format!("no storage is selected for {subject}");
    if let Some(limit) = store.query_max_lag {
        message.push_str(&format!(" with max_lag = {limit}s"));
    }
    message
}
