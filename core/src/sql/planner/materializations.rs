//! The choice among the implementations of a recovery record (semantics
//! §5.4.2, architecture §3.10, docs/sql-generation.md §7 p. 0): the record
//! holds every read and every recipe, of its properties and of the formulas
//! its tables store; the pass before the plan collects the demand on each
//! record (`conditions::walk`), `decide` chooses the set of reads of least
//! cost that covers it, and the planner takes the decision here, and only
//! here: which read enumerates the facts (`enumerator`), which read a
//! property is taken from (`property_source`) and whether a stored formula
//! is read from a table or computed (`stored_source`).
//!
//! A stage of aggregates (an input grouped by a key) whose image's record
//! stores every measure the query reads from it is read from that record
//! (semantics §5.4.2, item 4): the pass demands the measures of the record
//! (`Demand::stages`), the decision keeps the stages it reads
//! (`Decision::stages`), and the planner builds the stage's rows from the
//! record's reads instead of grouping (`Planner::served_column`).
//!
//! A stored formula whose computation reads other rows (a lookup through a
//! reference, an aggregate, a window) is a leaf: it is always read from a
//! table that stores it. A pure scalar formula over properties of the same
//! fact is satisfied by a table that stores it or by its inputs; it is read
//! from a table only when the chosen set holds one, so it never adds a read.
//!
//! With cost estimates, the query search chooses the enumerator and one
//! supplier per demand (including newly discovered demands). The walk
//! opens computed inputs and stages. The rules below for counting covers
//! and forcing alternatives apply to the planner without estimates.
//!
//! The cost of stages M1 and M2 is the number of reads: one more read is
//! one more join. Ties go to the least ordered list of table names. A read
//! the pass did not foresee is served without planning again, by a read of
//! the set, one already joined or the first by name (a stored formula
//! outside them is computed), and counted (`WorkKind::MaterializationMisses`):
//! the pass can lose only an optimisation, never rows.
mod covers;
mod suppliers;

use super::scope::RowsId;
use super::search;
use super::{Planner, Result};
use crate::interrupt::planning_charge;
use crate::storage::bindings::{ReadKind, Recovery};
use crate::storage::CellId;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Instant;

/// The explanation lists at most this many rejected sets.
const MOST_REJECTED: usize = 32;
/// A forced choice computes at most this many scalar stored formulas of a
/// set instead of reading them, in every combination.
const MOST_TOGGLED: usize = 3;

type Core<T> = std::result::Result<T, crate::CoreError>;

/// What a query reads on the facts of a record's set: a property by its
/// field, or a stored formula by its key (`semantic_plan::values::stored_key`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Want {
    Field(String),
    Cell(CellId),
}

/// Rendered formulas can coincide on different populations. Keep the keys
/// until the explanation is complete and qualify only ambiguous cell labels.
fn distinguish_cells(labels: &mut BTreeMap<Want, String>) {
    let mut used = BTreeSet::new();
    let mut repeated = BTreeSet::new();
    for label in labels.values() {
        if !used.insert(label.clone()) {
            repeated.insert(label.clone());
        }
    }
    for (want, label) in labels {
        let Want::Cell(key) = want else { continue };
        if !repeated.contains(label) {
            continue;
        }
        let id = key.to_string();
        let mut width = 8;
        loop {
            let candidate = format!("{label} [{}]", &id[..width]);
            if used.insert(candidate.clone()) {
                *label = candidate;
                break;
            }
            if width == id.len() {
                // Even the full suffix may already be a literal field name.
                label.push('#');
            } else {
                width += 1;
            }
        }
    }
}

#[test]
fn explanation_distinguishes_stored_sums_with_the_same_rendering() {
    let all = Want::Cell(CellId::fixture("Deal.amount:sum{}"));
    let paid = Want::Cell(CellId::fixture("Paid.amount:sum{}"));
    let count = Want::Cell(CellId::fixture("Deal:count{}"));
    let mut labels = BTreeMap::from([
        (all.clone(), "sum(amount)".into()),
        (paid.clone(), "sum(amount)".into()),
        (count.clone(), "count()".into()),
    ]);
    distinguish_cells(&mut labels);
    assert_ne!(labels[&all], labels[&paid]);
    for key in [all, paid] {
        assert!(labels[&key].starts_with("sum(amount) ["));
    }
    assert_eq!(labels[&count], "count()");
}

/// The demand on a record: what the query reads on the facts of its set,
/// and for each stored formula that is a pure scalar formula over the same
/// fact what it is computed from (a leaf has no entry: a table only).
/// `stages` are the stages of aggregates whose rows the record (of their
/// image, or of `Unit` without a key) can supply, by stage population: the
/// measures each reads are among `wants`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Demand {
    pub wants: BTreeSet<Want>,
    pub inputs: BTreeMap<CellId, BTreeSet<Want>>,
    /// Formulas whose inputs the costed demand pass has opened instead.
    pub computed: BTreeSet<CellId>,
    pub stages: BTreeMap<String, StageDemand>,
}

/// A stage of aggregates the record of its image serves (semantics §5.4.2,
/// item 4): the population key of the image the record recovers, and the
/// want of the record each measure the query reads from the stage is.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct StageDemand {
    pub image: String,
    pub measures: BTreeMap<CellId, Want>,
}

/// The reads of one record a query uses.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Decision {
    /// The read that enumerates the facts.
    pub enumerator: usize,
    /// The chosen reads, in record (name) order.
    pub reads: Vec<usize>,
    /// Explicit suppliers chosen by the query search, even if another
    /// selected read also stores the same property.
    pub fields: BTreeMap<String, usize>,
    /// What the pass saw read, with the inputs of the stored formulas
    /// computed: another read is a miss.
    pub demand: BTreeSet<Want>,
    /// The read each demanded stored formula is taken from; `None`: it is
    /// computed from its inputs.
    pub cells: BTreeMap<CellId, Option<usize>>,
    /// The stages whose rows are read from the record's tables, by stage
    /// population; a demanded stage absent here (a forced choice) is built
    /// from its input.
    pub stages: BTreeMap<String, StageDemand>,
}

/// A recovery record as one query reads it: its reads' recipes, built once,
/// and the decision for the query.
pub(crate) struct Record {
    pub binding: String,
    pub recovery: Recovery,
    pub fields: Vec<Arc<BTreeMap<String, CellId>>>,
    pub index: FieldIndex,
    pub decision: Decision,
}

impl PartialEq for Record {
    fn eq(&self, other: &Self) -> bool {
        self.binding == other.binding && self.decision == other.decision
    }
}

/// The decision of every record the pass saw read, with the explanation of
/// each one that has alternatives.
#[derive(Default)]
pub(crate) struct Decisions {
    pub records: BTreeMap<String, Decision>,
    pub explained: Vec<crate::sql::MaterializationChoice>,
    /// The record (binding) whose tables supply the rows of each stage read
    /// from a table, by stage population.
    pub stages: std::collections::HashMap<String, String>,
}

/// How a query chooses among the minimal covering sets of each record: the
/// cheapest (`None`), or the check mode that takes, for the records in key
/// order, the digits of `k` in the mixed radix of their numbers of
/// alternatives. `every` lists all minimal covering sets (the alternatives)
/// rather than stopping at the cheapest.
#[derive(Clone, Copy, Default)]
pub(crate) struct Mode {
    pub forced: Option<usize>,
    pub every: bool,
}

/// Decides every demanded record. A reference a chosen read stores by a key
/// of the referenced set (`reference_keys`) demands that key of the
/// referenced record; the decisions are made again until the demand is
/// stable (it only grows, so this ends).
pub(crate) fn decide_all(
    store: &crate::storage::Store,
    demand: &BTreeMap<String, Demand>,
    mode: Mode,
    deadline: Instant,
) -> Result<Decisions> {
    planning_charge(1)?;
    let mut demand = demand.clone();
    let mut recoveries = BTreeMap::new();
    loop {
        let mut decisions = Decisions::default();
        let mut forced = mode.forced;
        for (binding, wanted) in &demand {
            planning_charge(1)?;
            if !recoveries.contains_key(binding) {
                recoveries.insert(binding.clone(), recovery_of(store, binding)?);
            }
            let Some(recovery) = &recoveries[binding] else { continue };
            let (decision, explanation) = decide(store, binding, recovery, wanted, forced.as_mut(), mode.every, deadline)?;
            decisions.records.insert(binding.clone(), decision);
            decisions.explained.extend(explanation);
        }
        let mut grown = false;
        for (binding, decision) in &decisions.records {
            let Some(recovery) = &recoveries[binding] else { continue };
            for (key_binding, field) in reference_keys(store, recovery, decision)? {
                planning_charge(1)?;
                grown |= demand.entry(key_binding).or_default().wants.insert(Want::Field(field));
            }
        }
        if !grown {
            for (binding, decision) in &decisions.records {
                for stage in decision.stages.keys() {
                    planning_charge(1)?;
                    decisions.stages.insert(stage.clone(), binding.clone());
                }
            }
            return Ok(decisions);
        }
    }
}

/// The keys of referenced sets the chosen reads of a record find their
/// references by (semantics §5.4.1, rule 4): for each demanded property and
/// each stored formula read from a table, the inverse lookups of the recipe
/// it is taken by, as (record of the referenced set, its field). The
/// planner reads that key on the referenced record's rows when it resolves
/// the reference.
pub(crate) fn reference_keys(
    store: &crate::storage::Store,
    recovery: &Recovery,
    decision: &Decision,
) -> Result<Vec<(String, String)>> {
    let mut keys = Vec::new();
    let mut fetch = store.fetch();
    for want in &decision.demand {
        planning_charge(1)?;
        let cell = match want {
            Want::Field(field) => {
                let Some(source) = decision.source(recovery, field) else { continue };
                let Some(derivation) =
                    recovery.reads[source].fields.iter().find(|derivation| derivation.field == *field)
                else {
                    continue;
                };
                derivation.cell.clone()
            }
            Want::Cell(key) => {
                let Some(Some(source)) = decision.cells.get(key) else { continue };
                recovery
                    .stored_recipes(key)
                    .find(|(read, _)| read == source)
                    .and_then(|(_, stored)| stored.cell.clone())
            }
        };
        let Some(cell) = cell else { continue };
        for function in store.inverse_functions(&cell.cell(store)?)?.iter() {
            planning_charge(1)?;
            let cell = crate::storage::ReadCells::source_cell(&mut fetch, function)?;
            let crate::semantic_plan::values::Value::Metric(_) = &cell.result.value else { continue };
            let Some(source) = crate::semantic_plan::source::cell_source(&cell, &mut fetch)? else { continue };
            let Some((binding, referenced)) = store.selected_recovery(source.address())? else { continue };
            let index = FieldIndex::build(store, &referenced)?;
            let declared = store.physical_declared_metric(function)?;
            if let Some(name) = index.declared(function).or(index.declared(&declared)) {
                keys.push((binding, name.to_owned()));
            }
        }
    }
    Ok(keys)
}

/// The recovery of a record by its binding key.
fn recovery_of(store: &crate::storage::Store, binding: &str) -> Result<Option<Recovery>> {
    use crate::storage::bindings::Contract;
    if let Some(query) = store.query_recoveries.borrow().as_ref() {
        return Ok(query.record(binding));
    }
    Ok(match store.checked_physical_binding(binding)? {
        Some(physical) => match physical.contract {
            Contract::Recovery(recovery) => store.recovery_for_lag(recovery, store.query_max_lag)?,
            _ => None,
        },
        None => None,
    })
}

/// The requests of a demand on one record: the reads that store each want,
/// and the inputs of each scalar stored formula, closed under inputs.
struct Requests<'a> {
    recipes: BTreeMap<Want, Vec<usize>>,
    inputs: &'a BTreeMap<CellId, BTreeSet<Want>>,
}

impl<'a> Requests<'a> {
    fn new(recovery: &Recovery, demand: &'a Demand) -> Core<Self> {
        let mut requests = Self { recipes: BTreeMap::new(), inputs: &demand.inputs };
        let mut pending = demand.wants.iter().cloned().collect::<Vec<_>>();
        while let Some(want) = pending.pop() {
            planning_charge(1)?;
            if requests.recipes.contains_key(&want) {
                continue;
            }
            let recipes = match &want {
                Want::Field(field) => recovery.recipes(field).map(|(index, _)| index).collect(),
                Want::Cell(key) => {
                    pending.extend(demand.inputs.get(key).into_iter().flatten().cloned());
                    recovery.stored_recipes(key).map(|(index, _)| index).collect()
                }
            };
            requests.recipes.insert(want, recipes);
        }
        Ok(requests)
    }

    /// Whether a demanded want can be served at all: a property or a leaf
    /// needs a recipe, a scalar formula may be computed.
    fn servable(&self, want: &Want) -> bool {
        !self.recipes[want].is_empty() || matches!(want, Want::Cell(key) if self.inputs.contains_key(key))
    }

    /// The only reads that can serve `want` when it has no alternative of
    /// inputs.
    fn tables_only(&self, want: &Want) -> Option<&[usize]> {
        match want {
            Want::Cell(key) if self.inputs.contains_key(key) => None,
            _ => Some(&self.recipes[want]),
        }
    }

    /// Which of `wants` the reads `set` serve: a read stores it, or it is a
    /// scalar formula whose inputs they serve. Each want is evaluated once
    /// per set, so one evaluation is linear in the wants of the record.
    fn served<'r, 'w>(&'r self, wants: impl IntoIterator<Item = &'w Want>, set: &'r [usize]) -> Core<Served<'r>> {
        let mut served = Served { requests: self, set, known: BTreeMap::new() };
        for want in wants {
            served.check(want)?;
        }
        Ok(served)
    }

    /// The decision for the chosen reads: each stored formula from a read
    /// of the set (the enumerator first), else computed from its inputs,
    /// which join the demand.
    fn resolve(&self, want: &Want, decision: &mut Decision, computed: &BTreeSet<CellId>) -> Core<()> {
        let mut pending = vec![want];
        while let Some(want) = pending.pop() {
            planning_charge(1)?;
            if !decision.demand.insert(want.clone()) {
                continue;
            }
            let Want::Cell(key) = want else { continue };
            let source = if computed.contains(key) {
                None
            } else {
                decision.preferred(&self.recipes[want])
            };
            if source.is_none() {
                pending.extend(self.inputs.get(key).into_iter().flatten());
            }
            decision.cells.insert(*key, source);
        }
        Ok(())
    }
}

/// The wants one set of reads serves, each evaluated once (`Requests::served`).
struct Served<'r> {
    requests: &'r Requests<'r>,
    set: &'r [usize],
    known: BTreeMap<Want, bool>,
}

impl Served<'_> {
    /// A table breaks a cycle. Otherwise a formula cannot supply itself.
    /// The provisional false is visible only to a back edge on this stack.
    fn check(&mut self, want: &Want) -> Core<bool> {
        let mut stack = vec![(want, false)];
        while let Some((current, finish)) = stack.pop() {
            planning_charge(1)?;
            let inputs = match current {
                Want::Cell(key) => self.requests.inputs.get(key),
                Want::Field(_) => None,
            };
            if finish {
                let all = inputs.unwrap().iter().all(|input| self.get(input));
                self.known.insert(current.clone(), all);
            } else if !self.known.contains_key(current) {
                let stored = self.requests.recipes.get(current)
                    .is_some_and(|recipes| recipes.iter().any(|index| self.set.contains(index)));
                self.known.insert(current.clone(), stored);
                if let Some(inputs) = inputs.filter(|_| !stored) {
                    stack.push((current, true));
                    stack.extend(inputs.iter().map(|input| (input, false)));
                }
            }
        }
        Ok(self.get(want))
    }

    fn get(&self, want: &Want) -> bool {
        self.known.get(want).copied().unwrap_or(false)
    }
}

#[test]
fn coverage_interrupts_are_not_missing_recipes() {
    use crate::interrupt::{cancel_after, install, CANCELLED};
    use std::sync::atomic::{AtomicBool, Ordering};

    let key = CellId::fixture("scalar");
    let want = Want::Cell(key);
    let input = Want::Field("amount".into());
    let inputs = BTreeMap::from([(key, BTreeSet::from([input.clone()]))]);
    let requests = Requests {
        recipes: BTreeMap::from([(want.clone(), vec![]), (input, vec![0])]),
        inputs: &inputs,
    };
    let covers = || requests.served([&want], &[0]).map(|served| served.get(&want));
    let error = cancel_after(1, covers).unwrap_err();
    assert!(matches!(error, crate::CoreError::Limit(m) if m == CANCELLED));
    let flag = Arc::new(AtomicBool::new(true));
    install(flag.clone());
    let cancelled = covers();
    flag.store(false, Ordering::Release);
    assert!(matches!(cancelled, Err(crate::CoreError::Limit(message)) if message == CANCELLED));
    assert!(covers().unwrap());
    assert!(!requests.served([&want], &[]).unwrap().get(&want));
}

/// Pairwise disjoint lists of required recipes each cost a separate read
/// in addition to the mandatory reads. At that lower bound a cover takes
/// exactly one from each list. Taking their least names gives the first
/// possible tie in record order. The caller must still check full coverage,
/// including enumeration and scalar dependencies.
fn least_at_bound<'a>(
    recipes: impl Iterator<Item = &'a [usize]>,
    mandatory: &BTreeSet<usize>,
) -> Core<Vec<usize>> {
    let mut groups = recipes.collect::<Vec<_>>();
    groups.sort_unstable_by_key(|group| (group.len(), *group));
    let mut occupied = mandatory.clone();
    let mut candidate = mandatory.iter().copied().collect::<Vec<_>>();
    for group in groups {
        planning_charge(group.len())?;
        if let Some(first) = group.first() {
            if group.iter().all(|index| !occupied.contains(index)) {
                candidate.push(*first);
                occupied.extend(group.iter().copied());
            }
        }
    }
    candidate.sort_unstable();
    Ok(candidate)
}

#[test]
fn disjoint_recipe_bound_matches_exhaustive_covers() {
    // Every triple of nonempty recipe lists over four reads, with and
    // without a mandatory read. The first covering set by size and name wins.
    let mut sets = (0..16).map(|mask| {
        (0..4).filter(|bit| mask & (1 << bit) != 0).collect::<Vec<usize>>()
    }).collect::<Vec<_>>();
    sets.sort_by(|a, b| a.len().cmp(&b.len()).then(a.cmp(b)));
    let mut checked = 0;
    for required in sets.iter().take_while(|set| set.len() <= 1) {
        let mandatory = required.iter().copied().collect();
        for a in &sets[1..] {
            for b in &sets[1..] {
                for c in &sets[1..] {
                    let groups = [a.as_slice(), b.as_slice(), c.as_slice()];
                    let candidate = least_at_bound(groups.into_iter(), &mandatory).unwrap();
                    let covers = |set: &[usize]| {
                        required.iter().all(|read| set.contains(read))
                            && groups.iter().all(|group| group.iter().any(|read| set.contains(read)))
                    };
                    if candidate.len() > required.len() + 1 && covers(&candidate) {
                        assert_eq!(&candidate, sets.iter().find(|set| covers(set)).unwrap());
                        checked += 1;
                    }
                }
            }
        }
    }
    assert!(checked > 0);
}

enum Rejection {
    Missing(Want),
    Reason(String),
}

struct Selection {
    decision: Decision,
    alternatives: usize,
    approximate: bool,
    rejected: Vec<(Vec<usize>, Rejection)>,
}

/// The set of reads of `recovery` for `demand`: one that enumerates the
/// facts and serves every demanded want, of least cost, then least by the
/// ordered names of its tables (semantics §5.4.2).
///
/// The candidates are the reads that store a demanded want or an input of
/// a demanded scalar formula, plus the first table of the whole set by name
/// when none of them enumerates. A candidate that is the only recipe of a
/// property or a leaf (or the only enumerator) is in every covering set;
/// search branches only on providers of an unmet requirement. The first
/// covering set by size and name wins. A forced probe lists all minimal
/// covers and takes digit `forced % alternatives`, leaving the quotient
/// for the next record. When time or memory runs out, keep the best
/// complete cover or construct a greedy one. Every
/// demanded stage is read from the chosen reads (their measures are wants);
/// a forced choice also builds each one from its input in turn.
fn legacy(
    recovery: &Recovery,
    demand: &Demand,
    requests: &Requests<'_>,
    wanted: &[Want],
    first: usize,
    forced: Option<&mut usize>,
    every: bool,
    deadline: Instant,
) -> Core<Selection> {
    let reads = &recovery.reads;
    let single = reads.len() == 1 || reads[first].kind == ReadKind::Partition;
    // Every demanded stage is read from the tables, except the one a forced
    // choice builds from its input.
    let decided = |chosen: Vec<usize>, enumerator: usize, computed: &BTreeSet<CellId>, built: Option<&String>| {
        let stages = demand.stages.iter().filter(|(stage, _)| Some(*stage) != built).map(|(stage, served)| (stage.clone(), served.clone())).collect();
        let mut decision = Decision { enumerator, reads: chosen, fields: BTreeMap::new(), demand: BTreeSet::new(), cells: BTreeMap::new(), stages };
        for want in wanted {
            requests.resolve(want, &mut decision, computed)?;
        }
        Ok::<_, crate::CoreError>(decision)
    };
    // The scalar stored formulas a set reads from a table though it serves
    // their inputs too: a forced choice also computes them (rows must not
    // depend on it), at most `MOST_TOGGLED` per set.
    let toggled = |set: &[usize]| -> Core<Vec<CellId>> {
        let mut served = requests.served(std::iter::empty(), set)?;
        let mut cells = Vec::new();
        'formulas: for (want, recipes) in &requests.recipes {
            planning_charge(1)?;
            let Want::Cell(key) = want else { continue };
            let Some(inputs) = requests.inputs.get(key) else { continue };
            if !recipes.iter().any(|index| set.contains(index)) {
                continue;
            }
            for input in inputs {
                if !served.check(input)? {
                    continue 'formulas;
                }
            }
            cells.push(*key);
            if cells.len() == MOST_TOGGLED {
                break;
            }
        }
        Ok(cells)
    };
    // The variants of the stages the record serves: all read from the
    // tables (0), or stage `i` built from its input (`i + 1`), so that a
    // forced choice compares the rows of every stage both ways.
    let stage_variants = demand.stages.len() + 1;
    // A partition is the one read of its record: nothing to choose but
    // whether a toggled formula is computed.
    let whole = |index: &usize| reads[*index].kind == ReadKind::Whole;
    let mut candidates = requests.recipes.values().flatten().copied().collect::<BTreeSet<_>>();
    if !candidates.iter().any(whole) {
        candidates.insert(first);
    }
    let mut mandatory = wanted
        .iter()
        .filter_map(|want| match requests.tables_only(want) {
            Some([only]) => Some(*only),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    let enumerators = candidates.iter().copied().filter(whole).collect::<Vec<_>>();
    if let [only] = enumerators.as_slice() {
        mandatory.insert(*only);
    }
    let free = candidates.difference(&mandatory).copied().collect::<Vec<_>>();
    let problem = covers::Problem { requests, wanted, enumerators: &enumerators, mandatory: &mandatory };
    let was_forced = forced.is_some();
    // Disjoint recipe families can prove optimality without branching.
    let mut minimal = Vec::new();
    let mut rejected = Vec::new();
    let mut approximate = false;
    if single || wanted.is_empty() {
        minimal.push(vec![first]);
    } else if !every && free.len() > 1 {
        let groups = wanted.iter().filter_map(|want| requests.tables_only(want));
        let candidate = least_at_bound(groups, &mandatory)?;
        if candidate.len() > mandatory.len() + 1 && problem.missing(&candidate)?.is_none() {
            minimal.push(candidate);
        }
    }
    if minimal.is_empty() {
        let found = problem.search(every, deadline)?;
        minimal = found.sets;
        rejected = found.rejected;
        approximate = found.approximate || minimal.is_empty();
    }
    let best = minimal.first().cloned();
    // Outside the optional search deadline, cancellation still applies.
    let cheapest = match best {
        Some(best) => best,
        None => {
            let mut set = mandatory.iter().copied().collect::<Vec<_>>();
            while problem.missing(&set)?.is_some() {
                // Compare total coverage: the baseline is the same for every
                // candidate. Keep the first by name on ties.
                let mut best = None;
                for &index in &free {
                    planning_charge(1)?;
                    if set.contains(&index) {
                        continue;
                    }
                    set.push(index);
                    let served = requests.served(wanted, &set)?;
                    let score = usize::from(set.iter().any(whole))
                        + wanted.iter().filter(|want| served.get(want)).count();
                    set.pop();
                    if best.is_none_or(|(previous, _)| score > previous) {
                        best = Some((score, index));
                    }
                }
                // A missing recipe stays a miss for the ordinary planner.
                let Some((_, next)) = best else { break };
                set.push(next);
                set.sort();
            }
            for index in set.clone().into_iter().rev() {
                planning_charge(1)?;
                if mandatory.contains(&index) {
                    continue;
                }
                let without = set.iter().copied().filter(|known| *known != index).collect::<Vec<_>>();
                if problem.missing(&without)?.is_none() {
                    set = without;
                }
            }
            set
        }
    };
    // Count and select from the same variants. Only a forced probe needs
    // to retain the computed cell lists after counting.
    let mut variants = Vec::new();
    let mut sets = 0;
    for set in minimal {
        planning_charge(1)?;
        if set != cheapest && rejected.len() < MOST_REJECTED {
            let reason = if cheapest.len() < set.len() {
                format!("costs {} reads", set.len())
            } else {
                "same cost, later by table names".into()
            };
            rejected.push((set.clone(), Rejection::Reason(reason)));
        }
        let cells = toggled(&set)?;
        sets += 1usize << cells.len();
        if was_forced {
            variants.push((set, cells));
        }
    }
    let alternatives = sets * stage_variants;
    let (mut chosen, mut computed, mut built) = (cheapest, BTreeSet::new(), None);
    if let Some(k) = forced.filter(|_| alternatives != 0) {
        let mut digit = *k % alternatives;
        *k /= alternatives;
        if let Some(stage) = (digit / sets).checked_sub(1) {
            built = demand.stages.keys().nth(stage);
        }
        digit %= sets;
        for (set, cells) in variants {
            planning_charge(1)?;
            let size = 1usize << cells.len();
            if digit < size {
                chosen = set;
                computed.extend(cells.into_iter().enumerate().filter_map(|(bit, cell)| {
                    (digit >> bit & 1 == 1).then_some(cell)
                }));
                break;
            }
            digit -= size;
        }
    }
    let enumerator = chosen.iter().copied().find(whole).unwrap_or(first);
    let decision = decided(chosen.clone(), enumerator, &computed, built)?;
    let rejected = rejected
        .into_iter()
        .filter(|(set, _)| *set != chosen)
        .take(MOST_REJECTED)
        .collect::<Vec<_>>();
    Ok(Selection { decision, alternatives, approximate, rejected })
}

pub(crate) fn decide(
    store: &crate::storage::Store,
    binding: &str,
    recovery: &Recovery,
    demand: &Demand,
    forced: Option<&mut usize>,
    every: bool,
    deadline: Instant,
) -> Result<(Decision, Option<crate::sql::MaterializationChoice>)> {
    let reads = &recovery.reads;
    let first = recovery
        .enumerators()
        .next()
        .map(|(index, _)| index)
        .ok_or_else(|| crate::CoreError::Internal("a recovery without a read that enumerates its facts".into()))?;
    planning_charge(1)?;
    let requests = Requests::new(recovery, demand)?;
    let wanted = demand.wants.iter().filter(|want| requests.servable(want)).cloned().collect::<Vec<_>>();
    let was_forced = forced.is_some();
    let every = every || was_forced;
    let single = reads.len() == 1 || reads[first].kind == ReadKind::Partition;
    let costed = search::active();
    let Selection { decision, alternatives, approximate, rejected } = if costed {
        let enumerators = recovery.enumerators().map(|(index, _)| index).collect::<Vec<_>>();
        let decision = suppliers::select(binding, &enumerators, demand, &requests, search::choose_for)?;
        // The global search owns the alternatives, not the legacy mixed radix.
        Selection { decision, alternatives: 1, approximate: false, rejected: Vec::new() }
    } else {
        legacy(recovery, demand, &requests, &wanted, first, forced, every, deadline)?
    };
    let mut labels = BTreeMap::new();
    for want in decision.demand.iter()
        .chain(demand.stages.values().flat_map(|stage| stage.measures.values()))
        .chain(rejected.iter().filter_map(|(_, reason)| match reason {
            Rejection::Missing(want) => Some(want),
            Rejection::Reason(_) => None,
        }))
    {
        labels.entry(want.clone()).or_insert_with(|| match want {
            Want::Field(field) => field.clone(),
            Want::Cell(key) => recovery
                .stored_formulas(key)
                .next()
                .map_or_else(|| key.to_string(), |stored| stored.subject.clone()),
        });
    }
    distinguish_cells(&mut labels);
    let label = |want: &Want| labels[want].clone();
    let names = |set: &[usize]| set.iter().map(|index| reads[*index].source.clone()).collect::<Vec<_>>();
    let sources = decision
        .demand
        .iter()
        .filter_map(|want| {
            let source = match want {
                Want::Field(field) => decision.source(recovery, field).map(|index| reads[index].source.clone()),
                Want::Cell(key) => match decision.cells.get(key) {
                    Some(Some(index)) => Some(reads[*index].source.clone()),
                    Some(None) => Some("computed".into()),
                    None => None,
                },
            };
            source.map(|source| (label(want), source))
        })
        .collect();
    let set = match store.require_result(&recovery.target.cell(store)?)?.r#type {
        crate::semantic_plan::values::StaticType::Set(dtype) => dtype.presentation()?,
        _ => String::new(),
    };
    let explanation = crate::sql::MaterializationChoice {
        set,
        demand: decision.demand.iter().map(label).collect::<BTreeSet<_>>().into_iter().collect(),
        tables: names(&decision.reads),
        enumerator: reads[decision.enumerator].source.clone(),
        sources,
        alternatives,
        forced: was_forced,
        approximate,
        rejected: rejected
            .into_iter()
            .map(|(set, reason)| crate::sql::RejectedTables {
                tables: names(&set),
                reason: match reason {
                    Rejection::Missing(want) => format!("does not store {}", label(&want)),
                    Rejection::Reason(reason) => reason,
                },
            })
            .collect(),
        stages: demand
            .stages
            .iter()
            .map(|(stage, served)| crate::sql::StageChoice {
                measures: served.measures.values().map(label).collect::<BTreeSet<_>>().into_iter().collect(),
                source: match decision.stages.contains_key(stage) {
                    true => "table".into(),
                    false => "input".into(),
                },
            })
            .collect(),
    };
    // A single read can still have an alternative in another identity
    // group. Check mode keeps it until whole plans have been validated.
    Ok((decision, (costed || every || !single || alternatives > 1).then_some(explanation)))
}

impl Decision {
    /// The read of the set `field` is taken from: the enumerator when it
    /// stores it, else the first read of the set by name that does.
    pub(crate) fn source(&self, recovery: &Recovery, field: &str) -> Option<usize> {
        if let Some(&read) = self.fields.get(field) {
            return Some(read);
        }
        let recipes = recovery.recipes(field).map(|(index, _)| index).collect::<Vec<_>>();
        self.preferred(&recipes)
    }

    fn preferred(&self, recipes: &[usize]) -> Option<usize> {
        if recipes.contains(&self.enumerator) {
            return Some(self.enumerator);
        }
        self.reads.iter().copied().find(|index| recipes.contains(index))
    }
}

/// What classifying a stored formula needs of a record as the demand pass
/// sees it (`scalar_inputs`).
pub(crate) trait ScalarRecord {
    /// Whether the population key is the record's own set.
    fn own(&mut self, key: &str) -> Core<bool>;
    /// The field of the record that stores a property declared on a wider
    /// set (a stored subset), by the property's formula.
    fn declared(&mut self, field: &CellId) -> Option<String>;
    /// The key of a cell when the record stores it.
    fn stored(&mut self, cell: &CellId) -> Core<Option<CellId>>;
    fn fetch(&mut self) -> &mut dyn crate::storage::ReadCells;
}

/// Whether the stored formula `root` is a pure scalar formula over
/// properties of the same fact, and its inputs: the properties it reads
/// (`Want::Field`) and the stored formulas below it (`Want::Cell`, not
/// walked into); `None` when computing it needs a row operation (a lookup
/// through a reference, an aggregate, a window, `top`, an `in` query, a set
/// of other facts): a leaf, always read from a table. The demand pass
/// classifies with it; the planner only follows the decision.
pub(crate) fn scalar_inputs(record: &mut dyn ScalarRecord, root: &CellId) -> Core<Option<BTreeSet<Want>>> {
    let mut inputs = BTreeSet::new();
    let mut visited = std::collections::HashSet::new();
    Ok(scalar_cell(record, root, root, &mut inputs, &mut visited, 0)?.then_some(inputs))
}

fn scalar_cell(
    record: &mut dyn ScalarRecord,
    root: &CellId,
    cell: &CellId,
    inputs: &mut BTreeSet<Want>,
    visited: &mut std::collections::HashSet<CellId>,
    depth: usize,
) -> Core<bool> {
    use crate::semantic_plan::values::{Source, Value};
    planning_charge(1)?;
    if depth > crate::semantic_plan::depth::MAX_FORMULA_DEPTH {
        return Ok(false);
    }
    if cell != root {
        if let Some(key) = record.stored(cell)? {
            if key != *root {
                inputs.insert(Want::Cell(key));
                return Ok(true);
            }
        }
    }
    if !visited.insert(*cell) {
        return Ok(true);
    }
    let (formula, value) = record.fetch().read(cell)?;
    match value.value {
        Value::Literal { expression } => scalar_expression(record, root, &formula, &expression, inputs, visited, depth),
        Value::Metric(plan) if !matches!(plan.source, Source::Group { .. }) => {
            scalar_expression(record, root, &formula, &plan.expression, inputs, visited, depth)
        }
        _ => Ok(false),
    }
}

fn scalar_expression(
    record: &mut dyn ScalarRecord,
    root: &CellId,
    formula: &crate::storage::CellFormula,
    expr: &crate::semantic_plan::Expr,
    inputs: &mut BTreeSet<Want>,
    visited: &mut std::collections::HashSet<CellId>,
    depth: usize,
) -> Core<bool> {
    use crate::formula::ExpressionKind;
    use crate::semantic_plan::values::Value;
    use crate::semantic_plan::Expr;
    match expr {
        Expr::Input(cell) => scalar_cell(record, root, cell, inputs, visited, depth + 1),
        Expr::Apply { function, receiver } => {
            let cell = record.fetch().source_cell(receiver)?;
            if !matches!(cell.result.value, Value::Set { .. }) {
                return Ok(false);
            }
            let Some(source) = crate::semantic_plan::source::cell_source(&cell, record.fetch())? else {
                return Ok(false);
            };
            if !record.own(source.address())? {
                return Ok(false);
            }
            scalar_cell(record, root, function, inputs, visited, depth + 1)
        }
        Expr::Lookup { .. } => Ok(false),
        Expr::Node(node) => match &node.kind {
            ExpressionKind::Window { .. }
            | ExpressionKind::Aggregate { .. }
            | ExpressionKind::Top { .. }
            | ExpressionKind::InQuery { .. } => Ok(false),
            ExpressionKind::Field { .. } => {
                if subset_reference(formula, record.fetch())? {
                    return Ok(false);
                }
                match record.declared(&formula.id()?) {
                    Some(field) => {
                        inputs.insert(Want::Field(field));
                        Ok(true)
                    }
                    None => Ok(false),
                }
            }
            kind => {
                let mut expressions = Vec::new();
                let (mut plans, mut sources) = (0, 0);
                kind.visit_refs(
                    &mut |expr| {
                        expressions.push(expr.clone());
                        Ok(())
                    },
                    &mut |_| {
                        plans += 1;
                        Ok(())
                    },
                    &mut |_| {
                        sources += 1;
                        Ok(())
                    },
                )?;
                if plans + sources > 0 {
                    return Ok(false);
                }
                for expr in expressions {
                    planning_charge(1)?;
                    if !scalar_expression(record, root, formula, &expr, inputs, visited, depth + 1)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
        },
    }
}

/// A reference declared into a filtered subset: reading it checks the
/// subset's condition on the found fact (rule 4), a row operation.
fn subset_reference(
    formula: &crate::storage::CellFormula,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Core<bool> {
    use crate::semantic_plan::values::Source;
    use crate::storage::cell_operation::Operation;
    let (Operation::SourceField { .. }, Some(crate::storage::CellInput::Cell(set))) =
        (&formula.operation, formula.inputs.get(1))
    else {
        return Ok(false);
    };
    let (set_formula, completed) = fetch.read(set)?;
    let Some(source) = crate::semantic_plan::values::population_of(completed.value) else {
        return Ok(false);
    };
    let members = match crate::semantic_plan::values::resolve_source(&source, &set_formula, &mut *fetch)? {
        Source::Union(members) => members,
        single => vec![single],
    };
    Ok(members.iter().any(|member| matches!(member, Source::Filter { .. })))
}

impl Planner<'_> {
    /// The record selected for the population `key`, with the decision of
    /// this query; one per record and query.
    pub(super) fn record(&mut self, key: &str) -> Result<Option<Arc<Record>>> {
        let Some((binding, recovery)) = self.store.selected_recovery(key)? else {
            return Ok(None);
        };
        if let Some(known) = self.records.get(&binding) {
            return Ok(Some(known.clone()));
        }
        // A record the pass did not see read: the cheapest set for no
        // demand, the first enumerator by name.
        let decision = match self.decisions.records.get(&binding) {
            Some(decision) => decision.clone(),
            None => decide(self.store, &binding, &recovery, &Demand::default(), None, false, Instant::now())?.0,
        };
        let fields = recovery
            .reads
            .iter()
            .map(|read| Ok(Arc::new(self.store.recovery_fields(read)?)))
            .collect::<Result<Vec<_>>>()?;
        let index = FieldIndex::build(self.store, &recovery)?;
        let record = Arc::new(Record { binding: binding.clone(), recovery, fields, index, decision });
        self.records.insert(binding, record.clone());
        Ok(Some(record))
    }

    /// The read of `record` whose table population is `key`, read on rows
    /// that hold read `held` (a column of another table of the record): a
    /// read outside the decision is a miss.
    pub(super) fn read_of_population(
        &mut self,
        record: &Record,
        held: usize,
        key: &str,
    ) -> Result<Option<usize>> {
        let mut matches = Vec::new();
        for (index, read) in record.recovery.reads.iter().enumerate() {
            if self.read_key(&read.population)?.as_deref() == Some(key) {
                matches.push(index);
                if !search::active() {
                    break;
                }
            }
        }
        let index = match matches.as_slice() {
            [] => return Ok(None),
            [only] => *only,
            _ => matches[search::choose_for(format!("population:{:?}:{key}", record.binding), matches.len())?],
        };
        if index != held && !record.decision.reads.contains(&index) {
            self.materialization_misses += 1;
        }
        Ok(Some(index))
    }

    /// The read of `record` that enumerates its facts.
    pub(super) fn enumerator(&self, record: &Record) -> usize {
        record.decision.enumerator
    }

    /// The read `field` is taken from on `rows`, which hold read `current`
    /// of `record`; `None` when no read recovers it. A property the pass
    /// did not see read is a miss: it is served by a read of the set, one
    /// already joined on the rows, or the first by name.
    pub(super) fn property_source(
        &mut self,
        rows: RowsId,
        record: &Record,
        current: usize,
        field: &str,
    ) -> Result<Option<usize>> {
        let decision = &record.decision;
        if let Some(&read) = decision.fields.get(field) {
            return Ok(Some(read));
        }
        let recipes = record.recovery.recipes(field).map(|(index, _)| index).collect::<Vec<_>>();
        if recipes.is_empty() {
            return Ok(None);
        }
        if search::active() {
            self.materialization_misses += 1;
            return Ok(Some(suppliers::supplier(
                &record.binding, decision.enumerator, &Want::Field(field.to_owned()), &recipes, &mut search::choose_for,
            )?));
        }
        if recipes.contains(&current) {
            return Ok(Some(current));
        }
        let preferred = decision.preferred(&recipes);
        if preferred.is_some() && decision.demand.contains(&Want::Field(field.to_owned())) {
            return Ok(preferred);
        }
        self.materialization_misses += 1;
        let joined = self.joined_reads.get(&rows);
        Ok(preferred
            .or_else(|| {
                recipes.iter().copied().find(|index| {
                    joined.is_some_and(|joined| joined.contains(&record.recovery.reads[*index].binding))
                })
            })
            .or(recipes.first().copied()))
    }

    /// The recipes of the stored formula `key` in `record`: each read that
    /// supplies it with the implementation cell over that read. Built once
    /// per record and formula.
    pub(super) fn stored_recipes(&mut self, record: &Record, key: &CellId) -> Result<Arc<[(usize, CellId)]>> {
        let address = (record.binding.clone(), *key);
        if let Some(known) = self.stored_recipes.get(&address) {
            return Ok(known.clone());
        }
        let mut recipes = Vec::new();
        for (read, stored) in record.recovery.stored_recipes(key) {
            if let Some(cell) = &stored.cell {
                recipes.push((read, cell.cell(self.store)?));
            }
        }
        let recipes: Arc<[(usize, CellId)]> = recipes.into();
        self.stored_recipes.insert(address, recipes.clone());
        Ok(recipes)
    }

    /// The read the stored formula `key` is taken from on `rows`, which
    /// hold read `held` of `record`; `None`: it is computed. The decision
    /// says which; a read held by the rows serves it without a join. A
    /// formula the pass did not see read is a miss: it is taken from a read
    /// the rows hold or the decision chose, else computed.
    pub(super) fn stored_source(
        &mut self,
        rows: RowsId,
        record: &Record,
        held: usize,
        key: &CellId,
        recipes: &[(usize, CellId)],
    ) -> Result<Option<usize>> {
        let stores = |index: usize| recipes.iter().any(|(read, _)| *read == index);
        Ok(match record.decision.cells.get(key) {
            Some(None) => None,
            Some(Some(_)) if !search::active() && stores(held) => Some(held),
            Some(Some(source)) => Some(*source),
            None => {
                // The pass and the planner disagree: always a miss.
                self.materialization_misses += 1;
                if search::active() {
                    if recipes.is_empty() || search::choose_for(format!("formula:{}:{key}", record.binding), 2)? == 1 {
                        return Ok(None);
                    }
                    let reads = recipes.iter().map(|(read, _)| *read).collect::<Vec<_>>();
                    return Ok(Some(suppliers::supplier(
                        &record.binding, record.decision.enumerator, &Want::Cell(*key), &reads, &mut search::choose_for,
                    )?));
                }
                if stores(held) {
                    return Ok(Some(held));
                }
                let joined = self.joined_reads.get(&rows);
                recipes.iter().map(|(read, _)| *read).find(|read| {
                    record.decision.reads.contains(read)
                        || joined.is_some_and(|joined| joined.contains(&record.recovery.reads[*read].binding))
                })
            }
        })
    }
}

/// Index each target view by declaration. Its local names can differ
/// from the original property names on both the set and its subsets.
pub(crate) struct FieldIndex {
    declared: std::collections::HashMap<CellId, String>,
}

impl FieldIndex {
    pub(crate) fn build(
        store: &crate::storage::Store,
        recovery: &Recovery,
    ) -> std::result::Result<Self, crate::CoreError> {
        let selection = recovery.target_selection.cell(store)?;
        let mut index = Self { declared: Default::default() };
        for (name, cell) in crate::storage::bindings::columns(store, &selection)? {
            index.declared.entry(cell).or_insert(name);
        }
        Ok(index)
    }

    /// The field whose declared property is `field`.
    pub(crate) fn declared(&self, field: &CellId) -> Option<&str> {
        self.declared.get(field).map(String::as_str)
    }
}

/// Whether rows recovered for the set `target` hold facts of the declared
/// set `domain` (a stored subset holds facts of its base): the planner reads
/// a metric of `domain` on them (`Planner::holder`), and the demand pass
/// attributes the read to their record. One predicate for both.
pub(crate) fn holds_facts_of(
    target: &crate::semantic_plan::Type,
    domain: &crate::semantic_plan::Type,
) -> std::result::Result<bool, crate::CoreError> {
    target.subtype(domain)
}

/// What deciding whether a stored subset's record promises a property of a
/// base without a recovery needs of the records: the pass and the planner
/// look their records up their own way, the decision is one
/// (`declared_on_subset`).
pub(crate) trait SubsetRecords {
    /// Whether a record is selected for the population key.
    fn recovered(&mut self, key: &str) -> Core<bool>;
    /// The field of the record selected for `key` whose declared property
    /// is `function` or `behind` (`FieldIndex::declared`).
    fn declared(&mut self, key: &str, function: &CellId, behind: &CellId) -> Core<Option<String>>;
    fn fetch(&mut self) -> &mut dyn crate::storage::ReadCells;
}

/// The value type of a reference metric without `Null`: the set its facts
/// are read on.
pub(crate) fn reference_type(value: &crate::semantic_plan::values::StaticType) -> Core<Option<crate::semantic_plan::Type>> {
    let crate::semantic_plan::values::StaticType::Metric(metric) = value else { return Ok(None) };
    let null = crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
    Ok(Some(metric.result.without_null(&null)?))
}

/// The record of the stored subset `subset` (a refinement of a declared
/// base) that promises the property `function` of a base without a recovery:
/// its population key and the promised field. Such a property read on a
/// fact of the subset is read on the subset's rows (`Planner::
/// declared_on_subset`) and demanded of its record (`Walk::
/// demand_on_subset`): one decision for both.
pub(crate) fn declared_on_subset(
    records: &mut dyn SubsetRecords,
    function: &CellId,
    subset: &crate::semantic_plan::Type,
) -> Core<Option<(String, String)>> {
    use crate::semantic_plan::values::{metric_behind, population_key, Source, Value};
    if subset.refinement_parent().is_none() {
        return Ok(None);
    }
    let cell = records.fetch().source_cell(function)?;
    let Value::Metric(_) = &cell.result.value else { return Ok(None) };
    let base = crate::semantic_plan::source::for_cell(function, records.fetch())?;
    if records.recovered(base.address())? {
        return Ok(None);
    }
    let key = population_key(&Source::Nominal { domain: subset.clone() }, &cell.formula, records.fetch())?;
    let behind = metric_behind(*function, records.fetch())?;
    Ok(records.declared(&key, function, &behind)?.map(|field| (key, field)))
}

/// The population keys of the set whose record can serve a stage of
/// aggregates over `input` by `key` (semantics §5.4.2, item 4): its image
/// `key:image()`, or, without a key, `Unit` (the one group of a total).
/// Same input and same key cells give the same key.
pub(crate) fn stage_images(
    input: &crate::semantic_plan::values::Source,
    key: Option<&crate::semantic_plan::Expr>,
    formula: &crate::storage::CellFormula,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Core<Vec<String>> {
    use crate::semantic_plan::values::{population_key, Source};
    let sources = match key {
        Some(key) => vec![Source::Image { input: Box::new(input.clone()), key: key.clone() }],
        None => vec![
            Source::Unit,
            Source::Nominal {
                domain: crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Unit),
            },
        ],
    };
    sources.iter().map(|source| population_key(source, formula, &mut *fetch)).collect()
}

/// The measures a record of the image `image` (a population key; `Unit`
/// for a total) supplies to the stage of groups `group` (its population
/// key): each aggregate cell of that stage a table of the whole image or an
/// optional one stores, with the want of the record that reads it. A
/// stored entry names the aggregate through publications on the image, the
/// groups, or a declared set every fact of the image belongs to (on any
/// other set a publication is null where the aggregate is not). A
/// record of parts serves no stage (M5). Linear in the record's entries.
pub(crate) fn stage_measures(
    recovery: &Recovery,
    image: &str,
    group: &str,
    target: Option<&crate::semantic_plan::Type>,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Core<BTreeMap<CellId, Want>> {
    let mut measures = BTreeMap::new();
    if !recovery.parts.is_empty() {
        return Ok(measures);
    }
    let whole = |index: usize| matches!(recovery.reads[index].kind, ReadKind::Whole | ReadKind::Optional);
    let mut seen = BTreeSet::new();
    for stored in &recovery.stored {
        planning_charge(1)?;
        if !seen.insert((stored.formula, stored.field.clone())) {
            continue;
        }
        let (want, everywhere) = match &stored.field {
            Some(field) => {
                let mut recipes = recovery.recipes(field).map(|(index, _)| index).peekable();
                let some = recipes.peek().is_some();
                (Want::Field(field.clone()), some && recipes.all(whole))
            }
            None => {
                let mut recipes = recovery.stored_recipes(&stored.formula).map(|(index, _)| index).peekable();
                let some = recipes.peek().is_some();
                (Want::Cell(stored.formula), some && recipes.all(whole))
            }
        };
        if !everywhere {
            continue;
        }
        for measure in measures_behind(stored.formula, image, group, target, fetch)? {
            measures.entry(measure).or_insert_with(|| want.clone());
        }
    }
    Ok(measures)
}

/// The metrics of the groups of the stage `group` (an aggregate, and the
/// publications of it on the same groups) a stored formula is, through
/// publications and applications on the image, the groups, or a declared
/// set covering the image's facts.
fn measures_behind(
    start: CellId,
    image: &str,
    group: &str,
    target: Option<&crate::semantic_plan::Type>,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Core<Vec<CellId>> {
    use crate::semantic_plan::values::{Source, Value};
    use crate::semantic_plan::Expr;
    let mut current = start;
    let mut seen = std::collections::HashSet::new();
    let mut measures = Vec::new();
    while seen.insert(current) {
        planning_charge(1)?;
        let cell = fetch.source_cell(&current)?;
        let Value::Metric(plan) = &cell.result.value else { break };
        let source = crate::semantic_plan::source::for_cell(&current, fetch)?;
        let own = source.address();
        if matches!(plan.source, Source::Group { .. }) {
            if own != group {
                break;
            }
            measures.push(current);
            match plan.expression {
                Expr::Input(inner) => {
                    current = inner;
                    continue;
                }
                _ => break,
            }
        }
        if !measures.is_empty() || matches!(&plan.expression, Expr::Node(_)) {
            break;
        }
        let covering = own == image
            || own == group
            || match (source.nominal_domain(), target) {
                (Some(domain), Some(target)) => holds_facts_of(target, domain)?,
                _ => false,
            };
        if !covering {
            break;
        }
        current = match plan.expression {
            Expr::Input(inner) => inner,
            Expr::Apply { function, receiver } => {
                let receiver = fetch.source_cell(&receiver)?;
                if !matches!(receiver.result.value, Value::Set { .. }) { break }
                let Some(facts) = crate::semantic_plan::source::cell_source(&receiver, fetch)? else { break };
                if facts.address() != own {
                    break;
                }
                function
            }
            _ => break,
        };
    }
    Ok(measures)
}
