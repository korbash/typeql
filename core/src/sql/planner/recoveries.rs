//! An automatic recovery is one compatible group of reads, e.g. tables
//! sharing an identity, or a complete partition. Never mix groups in one
//! population. The existing choice pass still decides the reads within it.
mod continuation;
mod independent;
use super::materializations::{Decision, Decisions, Mode};
use super::reuse::Plan;
use super::scope::RowsId;
use super::{
    context::{Alternatives, ChoiceKey},
    Attempt, Failure, Planner, QueryContext, Result, Store, Value,
};
use crate::storage::{bindings::Recovery, CellId};
pub(super) use continuation::{Continuation, PathRecords};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

type Selected = (String, Arc<Recovery>);

type Core<T> = std::result::Result<T, crate::CoreError>;

struct Group {
    population: String,
    index: usize,
    physical: Vec<String>,
    compute: bool,
}

// A failed path can also fall back to ordinary application. Use the
// same backtracking order as a failed read of a derived population.
enum Choice {
    Group(Group),
    Continuation {
        request: CellId,
        stored: CellId,
        expand: bool,
    },
}

/// The choice whatever else the query decided: a group by its population,
/// a continuation by its request and stored cell.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum ChoiceId {
    Group(String),
    Continuation(CellId, CellId),
}

/// An open choice with what its alternatives led to. `current` collects the
/// outcomes of the complete assignments tried under the present
/// alternative; `earlier` is the common set of the alternatives before it
/// and is absent once two of them differed.
struct Open {
    choice: Choice,
    current: BTreeSet<Arc<str>>,
    earlier: Option<Option<BTreeSet<Arc<str>>>>,
}

impl Open {
    fn new(choice: Choice) -> Self {
        Self { choice, current: BTreeSet::new(), earlier: Some(None) }
    }

    /// Closes the present alternative. True while every alternative so far
    /// led to the same outcomes.
    fn close(&mut self) -> bool {
        let current = std::mem::take(&mut self.current);
        self.earlier = match self.earlier.take() {
            Some(None) => Some(Some(current)),
            Some(Some(earlier)) if earlier == current => Some(Some(earlier)),
            _ => None,
        };
        self.earlier.is_some()
    }
}

impl Choice {
    fn multiple_groups(&self) -> bool {
        matches!(self, Self::Group(group) if group.physical.len() > 1)
    }

    fn id(&self) -> ChoiceId {
        match self {
            Self::Group(group) => ChoiceId::Group(group.population.clone()),
            Self::Continuation { request, stored, .. } => ChoiceId::Continuation(*request, *stored),
        }
    }

    fn advance(&mut self, successful: bool) -> bool {
        match self {
            Self::Group(group) => {
                group.index += 1;
                group.index < group.physical.len()
                    || (!successful && group.compute && group.index == group.physical.len())
            }
            Self::Continuation { expand, .. } if !successful && !*expand => {
                *expand = true;
                true
            }
            Self::Continuation { .. } => false,
        }
    }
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

/// The first fact found without its local key in this attempt: the recipe
/// that found it and the failure a use of the key reports.
struct MissingKey {
    recipe: Option<CellId>,
    message: String,
    population: String,
    definition: Option<String>,
}

#[derive(Default)]
pub(crate) struct QueryRecoveries {
    // All accesses, including re-reads by binding, see the same read indices.
    selected: BTreeMap<String, Option<String>>,
    records: BTreeMap<String, Arc<Recovery>>,
    continuations: BTreeMap<CellId, Option<Continuation>>,
    choices: Vec<Open>,
    /// Choices none of whose alternatives changed these outcomes.
    indifferent: BTreeSet<(ChoiceId, BTreeSet<Arc<str>>)>,
    /// The table whose rows did not hold the value the pass failed on.
    failed_rows: Option<String>,
    /// Failed assignments so far; beyond `MAX_FAILED_PASSES` the search stops.
    failed_passes: usize,
    probe: Probe,
    decoding: BTreeSet<CellId>,
    failed_recipe: Option<CellId>,
    missing_key: Option<MissingKey>,
    excluded: BTreeSet<CellId>,
    reference_inputs: Option<std::sync::Arc<BTreeSet<String>>>,
}

impl Attempt<'_> {
    pub(super) fn recovery(&self, population: &str) -> Core<Option<Selected>> {
        if let Some(record) = self.recoveries.borrow().selected(population) {
            return Ok(record);
        }
        let eligible = self.eligible_recoveries(population)?;
        self.recoveries
            .borrow_mut()
            .choose(self, population, eligible)
    }

    pub(super) fn eligible_recoveries(&self, population: &str) -> Core<Vec<(String, Recovery)>> {
        let store = self.store();
        let mut eligible = Vec::new();
        for (binding, recovery) in store.recovery_candidates(population, false)? {
            let (record, excluded) = match (self.independent, self.request.release) {
                (None, None) => store.recovery_for_lag(recovery, self.request.max_lag)?,
                (independent, release) => store.recovery_for_reads(
                    recovery,
                    self.request.max_lag,
                    Some(&|source| independent.is_none_or(|i| i.permits(source))
                        && release.is_none_or(|pin| pin.permits(source))),
                )?,
            };
            self.excluded_lag(excluded);
            if let Some(mut record) = record {
                if self.request.release.is_some_and(|pin| !pin.restrict(&mut record)) {
                    continue;
                }
                eligible.push((binding, record));
            }
        }
        Ok(eligible)
    }
}

/// A search that goes on after this many failed assignments is stopped: it
/// has not proved that nothing serves the query. Sixty-five choices whose
/// tables each lack a value take about 2200 passes when the failures arise
/// in the order the choices were opened.
pub(super) const MAX_FAILED_PASSES: usize = 10_000;

impl QueryRecoveries {
    /// The rows a failed read was made on, for the place of the failure.
    pub(super) fn failed_on(&mut self, binding: &str) {
        self.failed_rows = Some(binding.to_owned());
    }

    /// What the pass could not serve, where in the query and on which
    /// table's rows: the same value missing from two tables is two failures.
    pub(super) fn place(&mut self, failure: &Failure) -> Option<String> {
        let rows = self.failed_rows.take();
        let place = failure.place()?;
        Some(match rows {
            Some(rows) => format!("{place} on {rows}"),
            None => place,
        })
    }

    /// The failure of a search that has no further assignment: the first
    /// failure when every assignment was tried, and a stopped search
    /// otherwise.
    pub(super) fn exhausted(&self, first: Failure) -> Failure {
        if self.failed_passes <= MAX_FAILED_PASSES {
            return first;
        }
        Failure::Error(crate::CoreError::from(format!(
            "the search for a recovery was stopped after {MAX_FAILED_PASSES} passes; \
             its first failure: {}",
            first.into_error()
        )))
    }

    pub(super) fn rebuild(&mut self) {
        self.failed_rows = None;
        self.selected.clear();
        self.continuations.clear();
        self.records.clear();
        self.probe = Probe::default();
        self.failed_recipe = None;
        self.missing_key = None;
    }

    fn expand_continuation(&mut self, request: CellId, stored: CellId) -> bool {
        for open in &self.choices {
            if let Choice::Continuation {
                request: id,
                stored: key,
                expand,
            } = &open.choice
            {
                if *id == request && *key == stored {
                    return *expand;
                }
            }
        }
        self.choices.push(Open::new(Choice::Continuation {
            request,
            stored,
            expand: false,
        }));
        false
    }

    fn selected(&self, population: &str) -> Option<Option<Selected>> {
        Some(
            self.selected
                .get(population)?
                .as_ref()
                .map(|binding| (binding.clone(), self.records[binding].clone())),
        )
    }

    pub(super) fn record(&self, binding: &str) -> Option<Arc<Recovery>> {
        self.records.get(binding).cloned()
    }

    /// A data check asks for an independent recomputation of the value.
    pub(super) fn is_reference_request(&self) -> bool {
        self.reference_inputs.is_some()
    }

    pub(super) fn excluded(&self, cell: &CellId) -> bool {
        self.excluded.contains(cell)
    }

    fn choose(
        &mut self,
        context: &Attempt<'_>,
        population: &str,
        mut eligible: Vec<(String, Recovery)>,
    ) -> Core<Option<Selected>> {
        let store = context.store();
        if let Some(inputs) = &self.reference_inputs {
            independent::restrict(&mut eligible, inputs);
        }
        // A stored filter or image can be incomplete for this request.
        // Its logical computation is still an alternative.
        let compute = if let Some((_, record)) = eligible.first() {
            let target = record.target.cell(store)?;
            super::history::can_compute(target, &mut store.fetch())?
                || crate::semantic_plan::source::for_cell(&target, &mut store.fetch())?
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
            if let Some((i, choice)) =
                self.choices
                    .iter()
                    .enumerate()
                    .find_map(|(i, open)| match &open.choice {
                        Choice::Group(group) if group.population == population => Some((i, group)),
                        _ => None,
                    })
            {
                if choice.compute == compute && choice.physical == names() {
                    return self.select(store, population, eligible, choice.index);
                }
                self.choices.truncate(i);
            }
            if count > 1 {
                self.choices.push(Open::new(Choice::Group(Group {
                    population: population.into(),
                    index: 0,
                    physical: names(),
                    compute,
                })));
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
    ) -> Core<Option<Selected>> {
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
        // Only share the finished choice inside this attempt. Exclusions
        // above must never mutate a record seen by another planning pass.
        let record = Arc::new(record);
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

    /// The next assignment of the open choices after a complete one, whose
    /// passes all failed with `failure` (none: a pass succeeded or they
    /// differed).
    ///
    /// The search goes back in the order the choices were opened, but does
    /// not try them in every combination: with n choices of two
    /// alternatives a query nothing can serve would take 2^n passes. A
    /// choice all of whose alternatives led to the same failures is
    /// indifferent to them: where its first alternative leads to these
    /// failures again, the others are not tried. A failure names its place
    /// in the query and the table read, so a choice that matters shows by
    /// a changed failure. No assignment is left either when all were tried
    /// or when the search was stopped (`exhausted`).
    pub(super) fn retry(&mut self, successful: bool, failure: Option<&str>) -> bool {
        self.missing_key = None;
        self.failed_rows = None;
        if !successful {
            self.failed_passes += 1;
            if self.failed_passes > MAX_FAILED_PASSES {
                return false;
            }
        }
        if successful {
            self.failed_recipe = None;
        }
        self.selected.clear();
        self.continuations.clear();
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
        // A success is an outcome no choice is indifferent to.
        let outcome: Option<Arc<str>> = failure.filter(|_| !successful).map(Arc::from);
        for open in &mut self.choices {
            match &outcome {
                Some(failure) => {
                    open.current.insert(failure.clone());
                }
                None => open.earlier = None,
            }
        }
        while let Some(mut open) = self.choices.pop() {
            let key = (open.choice.id(), std::mem::take(&mut open.current));
            // Only the first alternative stands for the others, and only
            // while every assignment under it failed.
            if outcome.is_some() && open.earlier == Some(None) && self.indifferent.contains(&key) {
                continue;
            }
            open.current = key.1;
            let same = open.close();
            // Computing a derived set is a fallback. Only physical groups
            // become additional choices after a successful translation.
            if open.choice.advance(successful) {
                self.choices.push(open);
                return true;
            }
            if let (true, Some(Some(outcomes))) = (same, open.earlier) {
                self.indifferent.insert((key.0, outcomes));
            }
        }
        false
    }

    pub(super) fn plan(
        request: QueryContext<'_>,
        mut attempt: impl FnMut(&Attempt<'_>, Mode) -> Result<Plan>,
    ) -> Result<Plan> {
        let mut context = Attempt::new(request, None);
        let Mode { forced, every } = request.mode;
        let mut direct = every;
        let mut checked = Checked::default();
        let mut first = None;
        let mut local = 0usize;
        let mut successful = false;
        // The failure of every pass of the present assignment, if they agree.
        let mut failure: Option<Option<String>> = None;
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
                    Ok(mut plan) if !query.choices.iter().any(|open| open.choice.multiple_groups()) => {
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
                    let place = query.place(&error);
                    failure = match failure {
                        None => Some(place),
                        Some(known) if known == place => Some(known),
                        Some(_) => Some(None),
                    };
                    first.get_or_insert(error);
                }
                result => return result,
            }
            crate::interrupt::planning_charge(1)?;
            // Each compatible group has its own mixed radix. Only a
            // complete plan consumes an index of the external check.
            local += 1;
            if local >= variants {
                if !query.retry(successful, failure.take().flatten().as_deref()) {
                    return checked
                        .finish(forced.is_some())
                        .ok_or_else(|| query.exhausted(first.unwrap()));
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
            match &result {
                Err(Failure::NoStorage { .. }) => {
                    query.failed_recipe.get_or_insert(*cell);
                }
                Ok(value) if value.sql.missing_key() => {
                    if let Some(missing) = &mut query.missing_key {
                        missing.recipe.get_or_insert(*cell);
                    }
                }
                _ => {}
            }
        }
        result
    }

    /// The fact of the row a lookup found. Its metrics are read on that row,
    /// so its local key is needed only where the fact itself is a value: any
    /// injective key finds a fact (semantics §5.4.1, rule 4). `present` is
    /// null exactly where the lookup found no row.
    pub(super) fn found_fact(&mut self, key: &str, rows: RowsId, present: crate::sql::Sql) -> Result<Value> {
        let failed = self.attempt.recoveries.borrow().failed_recipe;
        let result = self.fact_of(key, rows);
        let Some(base) = self.rows(rows).domain.clone() else {
            return result;
        };
        let Err(Failure::NoStorage { message, population, definition }) = result else {
            return result;
        };
        let mut query = self.attempt.recoveries.borrow_mut();
        query.failed_recipe = failed;
        query.missing_key.get_or_insert(MissingKey { recipe: None, message, population, definition });
        drop(query);
        let part = self.rows(rows).part.clone();
        let absent = crate::sql::Sql::value(crate::sql::relation::ValueOp::MissingKey, [present]);
        Ok(Value::fact(absent, Some(base), Some(rows)).from_part(part.as_deref()))
    }

    /// A use of a local key that is not stored fails as a direct read of the
    /// key does, and excludes the recipe that found the fact without it.
    pub(super) fn require_key(&self, value: &crate::sql::Sql) -> Result<()> {
        if !value.missing_key() {
            return Ok(());
        }
        let mut query = self.attempt.recoveries.borrow_mut();
        let Some(missing) = query.missing_key.take() else {
            return super::defect("a missing local key without its lookup");
        };
        if let Some(recipe) = missing.recipe {
            query.failed_recipe.get_or_insert(recipe);
        }
        Err(Failure::NoStorage {
            message: missing.message,
            population: missing.population,
            definition: missing.definition,
        })
    }
}

pub(super) fn cyclic_recovery() -> Failure {
    Failure::NoStorage {
        message: "cyclic recovery through inverse keys".into(),
        population: String::new(),
        definition: None,
    }
}

pub(super) fn storage_message(max_lag: Option<u64>, subject: &str) -> String {
    let mut message = format!("no storage is selected for {subject}");
    if let Some(limit) = max_lag {
        message.push_str(&format!(" with max_lag = {limit}s"));
    }
    message
}

#[test]
fn retry_excludes_only_the_failed_implementation_and_stops_when_exhausted() {
    use super::materializations::Want;
    let store = Store::memory().unwrap();
    let attempt = Attempt::direct(&store);
    let bad = CellId::fixture("Deal.buyer.alternate");
    let good = CellId::fixture("Deal.buyer.id");
    let choose = || {
        attempt
            .choose_recipe(
                || ChoiceKey::Recipe("deals".into(), Want::Field("buyer".into()), 0),
                [Ok(bad), Ok(good)].into_iter(),
            )
            .unwrap()
    };
    let retry = |cell| {
        let mut query = attempt.recoveries.borrow_mut();
        query.failed_recipe = Some(cell);
        query.retry(false, None)
    };
    assert_eq!(choose(), Some(bad));
    assert!(retry(bad));
    assert_eq!(choose(), Some(good));
    assert!(retry(good));
    assert_eq!(choose(), None);
    assert!(!retry(good));
}

#[test]
fn unavailable_intermediate_fact_reopens_ordinary_application_once() {
    let request = CellId::fixture("Deal.buyer.city.country");
    let stored = CellId::fixture("User.city.country");
    let mut query = QueryRecoveries::default();
    assert!(!query.expand_continuation(request, stored));
    query.continuations.insert(request, None);
    assert!(query.retry(false, None));
    assert!(query.continuations.is_empty());
    assert!(query.expand_continuation(request, stored));
    assert!(!query.retry(false, None));
    assert!(!query.expand_continuation(request, stored));
    assert!(!query.retry(true, None));
}

/// A search over groups, each of some tables and possibly a computation. A
/// pass opens the groups a planner would find; `failure` gives its outcome.
/// Returns the passes and the assignments that succeeded: the first one, or
/// all of them when `every` assignment is wanted.
#[cfg(test)]
fn search(
    groups: &[(usize, bool)],
    every: bool,
    failure: impl Fn(&[usize]) -> Option<&'static str>,
) -> (usize, Vec<Vec<usize>>) {
    let mut query = QueryRecoveries::default();
    let mut found = Vec::new();
    for passes in 1.. {
        for (i, &(tables, compute)) in groups.iter().enumerate().skip(query.choices.len()) {
            query.choices.push(Open::new(Choice::Group(Group {
                population: format!("set {i}"),
                index: 0,
                physical: (0..tables).map(|table| format!("table {table}")).collect(),
                compute,
            })));
        }
        let chosen = query
            .choices
            .iter()
            .map(|open| match &open.choice {
                Choice::Group(group) => group.index,
                Choice::Continuation { .. } => unreachable!(),
            })
            .collect::<Vec<_>>();
        let failure = failure(&chosen);
        if failure.is_none() {
            found.push(chosen);
            if !every {
                return (passes, found);
            }
        }
        if !query.retry(failure.is_none(), failure) {
            return (passes, found);
        }
    }
    unreachable!()
}

/// Groups of one table and a computation, as stored derived sets are.
#[cfg(test)]
fn derived(n: usize) -> Vec<(usize, bool)> {
    vec![(1, true); n]
}

#[test]
fn a_failure_no_choice_changes_is_reported_without_trying_every_combination() {
    let (passes, found) = search(&derived(64), false, |_| Some("no storage of Root.missing"));
    assert_eq!((passes, found.len()), (65, 0));
}

#[test]
fn a_choice_that_changes_the_failure_is_still_found_among_indifferent_ones() {
    // Only the first opened group matters.
    let first = |chosen: &[usize]| (chosen[0] == 0).then_some("no storage of the first set");
    let (passes, found) = search(&derived(64), false, first);
    assert_eq!((passes, found.len()), (65, 1));
    // Two groups must both be computed; each shows by the table it read.
    let both = |chosen: &[usize]| match (chosen[0], chosen[40]) {
        (_, 0) => Some("no storage of v on the table of set 40"),
        (0, _) => Some("no storage of v on the table of set 0"),
        _ => None,
    };
    let (passes, found) = search(&derived(64), false, both);
    assert_eq!(found.len(), 1);
    assert!(passes < 400, "{passes}");
}

/// The limit of the rule: two choices that help only together and leave the
/// very same failure when changed alone are not found. The planner tells
/// such failures apart by the table read (`QueryRecoveries::place`).
#[test]
fn choices_that_change_the_failure_only_together_are_not_found() {
    let both = |chosen: &[usize]| (chosen[0] == 0 || chosen[1] == 0).then_some("no storage of v");
    let (passes, found) = search(&derived(2), false, both);
    assert_eq!((passes, found.len()), (3, 0));
}

#[test]
fn only_the_first_alternative_stands_for_the_others() {
    // The second group has three alternatives. Under the first alternative
    // of the first group none of them changes the failure. Under the second
    // one its first alternative fails differently, so the remaining two are
    // tried although the second repeats the known failure.
    let failure = |chosen: &[usize]| match (chosen[0], chosen[1]) {
        (0, _) | (1, 1) => Some("no storage of v"),
        (1, 0) => Some("no storage of w"),
        _ => None,
    };
    let (passes, found) = search(&[(1, true), (2, true)], false, failure);
    assert_eq!((passes, found), (6, vec![vec![1, 2]]));
}

#[test]
fn every_successful_assignment_is_listed_beside_indifferent_failures() {
    // Three groups of two tables. With the first table of the first group
    // nothing succeeds; with its second one the third group decides.
    let failure = |chosen: &[usize]| (chosen[0] == 0 || chosen[2] == 1).then_some("no storage of v");
    let (_, found) = search(&[(2, false); 3], true, failure);
    assert_eq!(found, [vec![1, 0, 0], vec![1, 1, 0]]);
}

#[test]
fn a_search_that_does_not_end_is_stopped_and_says_so() {
    // Each failure arises at the group opened last among those still on
    // their table: every prefix is tried again under each change.
    let last = |chosen: &[usize]| chosen.iter().rposition(|&index| index == 0).map(|i| PLACES[i]);
    const PLACES: [&str; 20] = [
        "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15",
        "16", "17", "18", "19",
    ];
    let mut query = QueryRecoveries::default();
    let mut passes = 0;
    loop {
        for i in query.choices.len()..PLACES.len() {
            query.choices.push(Open::new(Choice::Group(Group {
                population: format!("set {i}"),
                index: 0,
                physical: vec!["table".into()],
                compute: true,
            })));
        }
        let chosen = query
            .choices
            .iter()
            .map(|open| match &open.choice {
                Choice::Group(group) => group.index,
                Choice::Continuation { .. } => unreachable!(),
            })
            .collect::<Vec<_>>();
        passes += 1;
        let failure = last(&chosen).expect("the search is stopped before the last assignment");
        if !query.retry(false, Some(failure)) {
            break;
        }
    }
    assert_eq!(passes, MAX_FAILED_PASSES + 1);
    let stopped = query.exhausted(Failure::NoStorage {
        message: "no storage is selected for metric v".into(),
        population: String::new(),
        definition: None,
    });
    let message = stopped.into_error().to_string();
    assert!(message.contains("stopped after 10000 passes"), "{message}");
    assert!(message.contains("no storage is selected for metric v"), "{message}");
}
