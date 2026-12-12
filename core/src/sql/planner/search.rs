//! Whole-query physical search. A branch fixes a prefix of physical
//! decisions, not a set of covered columns. Only a fresh translation can
//! reveal the remaining choices, shared operations and hidden key reads.
//! All open branches have the safe lower bound zero. Break ties in FIFO
//! order, expanding the most constrained newly observed choices first.
use super::{reuse::Plan, Failure, Result, Store};
use crate::interrupt::{self, SEARCH_TIMEOUT};
use crate::statistics::{
    cost::{ComparisonMode, PlanCost},
    search::{Exclusion, RunnerUp, SearchReport, SearchStatus, StopReason},
};
use crate::CoreError;
use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    mem::size_of,
    rc::Rc,
    time::{Duration, Instant},
};

const MAX_QUEUE_BYTES: usize = 16 << 20;
pub(super) const MAX_BUDGET_MS: u64 = 5000;
pub(super) const MAX_RETAINED_BYTES: usize = 64 << 20;
const MEMORY: &str = "physical search memory";
const SCOPE: &str = "One compatible recovery per population and one choice per record. Whole grouped stages, stored formulas or their inputs, enumerators and field suppliers. Normalized operations are charged once per shared execution.";

pub(super) fn deadline(started: Instant, budget_ms: u64) -> Instant {
    let budget = Duration::from_millis(budget_ms.min(MAX_BUDGET_MS));
    // Admission and final SQL printing are outside the improvement deadline.
    started + budget - (budget / 10).min(Duration::from_millis(50))
}

#[derive(Clone, Debug)]
struct Step {
    key: Rc<str>,
    count: usize,
    selected: usize,
}

#[derive(Default)]
struct Trial {
    path: Vec<Step>,
    fixed: usize,
    by_key: BTreeMap<Rc<str>, usize>,
    bytes: usize,
    misses: u64,
    exclusions: Exclusions,
}

impl Trial {
    fn new(path: Vec<Step>) -> Self {
        Self {
            fixed: path.len(),
            bytes: path_bytes(&path),
            by_key: path
                .iter()
                .enumerate()
                .map(|(i, step)| (step.key.clone(), i))
                .collect(),
            path,
            ..Self::default()
        }
    }

    fn choose(&mut self, key: String, count: usize) -> std::result::Result<usize, CoreError> {
        if count == 0 {
            return Err(CoreError::Invalid("no eligible implementation".into()));
        }
        if let Some(&i) = self.by_key.get(key.as_str()) {
            let previous = &self.path[i];
            if previous.count != count {
                return Err(CoreError::Internal(format!(
                    "inconsistent physical alternatives for {key}"
                )));
            }
            return Ok(previous.selected);
        }
        if count == 1 {
            return Ok(0);
        }
        self.bytes = self.bytes.saturating_add(step_bytes(&key));
        if self.bytes > MAX_QUEUE_BYTES {
            return Err(CoreError::Limit(MEMORY.into()));
        }
        let key = Rc::<str>::from(key);
        self.by_key.insert(key.clone(), self.path.len());
        self.path.push(Step {
            key,
            count,
            selected: 0,
        });
        Ok(0)
    }
}

// One trial covers demand collection, growing inverse-key demand, and
// translation. Nested requests and unwinding restore the caller's trial.
thread_local! {
    static TRIAL: RefCell<Option<Trial>> = const { RefCell::new(None) };
}

fn with_trial<T>(trial: Trial, f: impl FnOnce() -> T) -> (Trial, T) {
    struct Reset(Option<Trial>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TRIAL.set(self.0.take());
        }
    }
    let _reset = Reset(TRIAL.replace(Some(trial)));
    let result = f();
    (TRIAL.take().unwrap(), result)
}

pub(super) fn active() -> bool {
    TRIAL.with_borrow(Option::is_some)
}

pub(super) fn choose_for(key: String, count: usize) -> std::result::Result<usize, CoreError> {
    interrupt::check()?;
    TRIAL.with_borrow_mut(|current| current.as_mut().expect("active search").choose(key, count))
}

pub(super) fn incomplete_demand() {
    misses(1);
}

pub(super) fn misses(count: u64) {
    if count > 0 {
        TRIAL.with_borrow_mut(|current| {
            if let Some(trial) = current {
                trial.misses = trial.misses.saturating_add(count);
            }
        });
    }
}

pub(crate) fn excluded_lag(table: &str) {
    TRIAL.with_borrow_mut(|current| {
        if let Some(trial) = current {
            trial.exclusions.add("freshness", table);
        }
    });
}

fn step_bytes(key: &str) -> usize {
    key.len() + size_of::<Step>() * 2 + size_of::<usize>() * 10
}

fn path_bytes(path: &[Step]) -> usize {
    path.iter().map(|step| step_bytes(&step.key)).sum()
}

/// Each unseen completion first differs at exactly one new decision.
/// Keep all siblings in one cursor, even for thousands of suppliers.
/// Replays of the fixed prefix can never schedule its siblings again.
struct Branches {
    path: Vec<Step>,
    pivots: Vec<usize>,
    next: usize,
    bytes: usize,
}

impl Branches {
    fn new(trial: Trial) -> Self {
        let mut pivots = (trial.fixed..trial.path.len()).collect::<Vec<_>>();
        pivots.sort_unstable_by_key(|&i| std::cmp::Reverse((trial.path[i].count, i)));
        Self {
            path: trial.path,
            pivots,
            next: 1,
            bytes: trial.bytes + 2 * size_of::<Self>(),
        }
    }

    fn take(&mut self) -> Vec<Step> {
        let &i = self.pivots.last().unwrap();
        let mut prefix = self.path[..=i].to_vec();
        prefix[i].selected = self.next;
        self.next += 1;
        if self.next == prefix[i].count {
            self.pivots.pop();
            self.next = 1;
        }
        prefix
    }
}

#[derive(Default)]
struct Frontier {
    queue: VecDeque<Branches>,
    pending: usize,
    bytes: usize,
    peak: usize,
    expanded: usize,
}

impl Frontier {
    fn expand(&mut self, trial: Trial) -> bool {
        if trial.fixed == trial.path.len() {
            return true;
        }
        self.expanded += trial.path.len() - trial.fixed;
        for choice in &trial.path[trial.fixed..] {
            self.pending = self.pending.saturating_add(choice.count - 1);
        }
        let branches = Branches::new(trial);
        if self.bytes + branches.bytes > MAX_QUEUE_BYTES {
            return false;
        }
        self.bytes += branches.bytes;
        self.peak = self.peak.max(self.bytes);
        self.queue.push_back(branches);
        true
    }

    fn next(&mut self) -> Option<Trial> {
        let mut branches = self.queue.pop_front()?;
        self.pending -= 1;
        let path = branches.take();
        if branches.pivots.is_empty() {
            self.bytes -= branches.bytes;
        } else {
            self.queue.push_back(branches);
        }
        Some(Trial::new(path))
    }
}

#[derive(Default)]
struct Exclusions(BTreeMap<&'static str, Exclusion>);

impl Exclusions {
    fn add(&mut self, reason: &'static str, message: &str) {
        let group = self.0.entry(reason).or_insert_with(|| Exclusion {
            reason: reason.into(),
            count: 0,
            examples: vec![],
        });
        group.count += 1;
        if group.examples.len() < 4 {
            let example = message.chars().take(256).collect::<String>();
            if !group.examples.contains(&example) {
                group.examples.push(example);
            }
        }
    }

    fn merge(&mut self, trial: Exclusions) {
        for (reason, group) in trial.0 {
            for message in &group.examples {
                self.add(reason, message);
            }
            self.0.get_mut(reason).unwrap().count += group.count - group.examples.len();
        }
    }

    fn reject(&mut self, failure: &Failure) {
        match failure {
            Failure::NoStorage { message, .. } => {
                let reason = if message.contains("inverse key") {
                    "key"
                } else {
                    "coverage"
                };
                self.add(reason, message);
            }
            Failure::Unsupported(message, _) => self.add("scope", message),
            _ => unreachable!("only a failed implementation can be excluded"),
        }
    }
}

struct Candidate {
    plan: Plan,
    cost: PlanCost,
    recipe: Vec<(Rc<str>, usize)>,
}

impl Candidate {
    fn bytes(&self) -> usize {
        self.plan
            .relation
            .weight()
            .saturating_add(self.cost.estimated_bytes())
            .saturating_add(
                self.recipe
                    .iter()
                    .map(|(key, _)| step_bytes(key))
                    .sum::<usize>(),
            )
    }
}

/// A newly encountered unknown term can invalidate *all* earlier row
/// comparisons. Keep a parallel structural ranking from the first trial,
/// so switching never loses an earlier winner or runner-up.
struct Ranking {
    mode: ComparisonMode,
    leaders: Vec<Rc<Candidate>>,
    structural: Vec<Rc<Candidate>>,
}

impl Ranking {
    fn new() -> Self {
        Self {
            mode: ComparisonMode::Rows,
            leaders: vec![],
            structural: vec![],
        }
    }

    fn insert(&mut self, plan: Plan, cost: PlanCost, path: &[Step]) {
        let mut recipe = path
            .iter()
            .map(|step| (step.key.clone(), step.selected))
            .collect::<Vec<_>>();
        recipe.sort_unstable();
        let candidate = Rc::new(Candidate { plan, cost, recipe });
        if self.mode == ComparisonMode::Rows {
            let previous = self.leaders.first().map(|winner| &winner.cost);
            self.mode = ComparisonMode::for_plans(previous.into_iter().chain([&candidate.cost]));
            if self.mode == ComparisonMode::Structural {
                self.leaders = std::mem::take(&mut self.structural);
            } else {
                Self::rank(&mut self.structural, ComparisonMode::Structural, &candidate);
            }
        }
        Self::rank(&mut self.leaders, self.mode, &candidate);
    }

    fn rank(leaders: &mut Vec<Rc<Candidate>>, mode: ComparisonMode, candidate: &Rc<Candidate>) {
        let i = leaders.partition_point(|known| {
            mode.compare(&known.cost, &candidate.cost)
                .then_with(|| known.recipe.cmp(&candidate.recipe))
                .is_lt()
        });
        if i < 2 {
            leaders.insert(i, candidate.clone());
            leaders.truncate(2);
        }
    }

    fn bytes(&self) -> usize {
        self.leaders
            .iter()
            .chain(
                self.structural
                    .iter()
                    .filter(|other| !self.leaders.iter().any(|entry| Rc::ptr_eq(entry, other))),
            )
            .fold(0usize, |total, plan| total.saturating_add(plan.bytes()))
    }

    fn finish(mut self) -> (Plan, PlanCost, Option<RunnerUp>) {
        drop(self.structural);
        let winner = Rc::into_inner(self.leaders.remove(0)).unwrap();
        let runner = self.leaders.pop().map(|other| {
            let cost = Rc::into_inner(other).unwrap().cost;
            let difference = (self.mode == ComparisonMode::Rows)
                .then(|| cost.known.checked_sub(winner.cost.known))
                .flatten();
            let reason = if difference.is_some_and(|n| n > 0) {
                "higher estimated work"
            } else if cost.reads > winner.cost.reads {
                "more reads"
            } else if self.mode == ComparisonMode::Structural
                && cost.operations.len() > winner.cost.operations.len()
            {
                "more operations"
            } else if self.mode.compare(&winner.cost, &cost).is_lt() {
                "table name order"
            } else {
                "stable recipe order"
            };
            RunnerUp {
                cost,
                difference,
                reason: reason.into(),
            }
        });
        (winner.plan, winner.cost, runner)
    }
}

fn elapsed_us(started: Instant) -> u64 {
    started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64
}

pub(super) fn plan(
    store: &Store,
    started: Instant,
    budget_ms: u64,
    mut attempt: impl FnMut() -> Result<Plan>,
) -> Result<Plan> {
    let deadline = deadline(started, budget_ms);
    let mut ranking = Ranking::new();
    let mut frontier = Frontier::default();
    let mut exclusions = Exclusions::default();
    let mut trial = Trial::default();
    let mut first_error = None;
    let (mut first_us, mut attempts, mut feasible, mut pruned, mut materialization_misses) =
        (0, 0, 0, 0, 0u64);
    let stop_reason = loop {
        interrupt::check()?;
        attempts += 1;
        let (mut observed, outcome) = with_trial(trial, || {
            interrupt::with_search_deadline(deadline, || {
                interrupt::check()?;
                crate::sql::relation::with_interning(|| {
                    // Normalization includes SQL printer preflight. Never keep
                    // a partially built or unpriced alternative as fallback.
                    let plan = attempt()?;
                    let cost = plan.relation.cost(store)?;
                    Ok((plan, cost))
                })
            })
        });
        // The improvement deadline is now out of scope. Mandatory
        // cancellation remains authoritative even if the trial timed out.
        interrupt::check()?;
        materialization_misses = materialization_misses.saturating_add(observed.misses);
        exclusions.merge(std::mem::take(&mut observed.exclusions));
        match outcome {
            Ok((plan, cost)) => {
                if feasible == 0 {
                    first_us = elapsed_us(started);
                }
                feasible += 1;
                ranking.insert(plan, cost, &observed.path);
            }
            Err(error @ (Failure::NoStorage { .. } | Failure::Unsupported(..))) => {
                exclusions.reject(&error);
                pruned += 1;
                first_error.get_or_insert(error);
            }
            Err(Failure::Error(CoreError::Limit(message)))
                if message == SEARCH_TIMEOUT || message == MEMORY =>
            {
                frontier.pending = frontier.pending.saturating_add(1);
                break if message == MEMORY {
                    StopReason::Memory
                } else {
                    StopReason::Time
                };
            }
            Err(error) => return Err(error),
        }
        if !frontier.expand(observed) {
            break StopReason::Memory;
        }
        if frontier.pending == 0 {
            break if materialization_misses == 0 {
                StopReason::Exhausted
            } else {
                StopReason::IncompleteDemand
            };
        }
        if Instant::now() >= deadline {
            break StopReason::Time;
        }
        if ranking.bytes() > MAX_RETAINED_BYTES {
            break StopReason::Memory;
        }
        trial = frontier.next().expect("pending search branch");
    };
    interrupt::check()?;
    if feasible == 0 {
        if stop_reason == StopReason::Exhausted {
            return Err(first_error.expect("exhausted search has an infeasible trial"));
        }
        let last = first_error
            .map(|error| error.into_error().to_string())
            .unwrap_or_else(|| "enumeration, field coverage and key recovery".into());
        return Err(CoreError::Invalid(format!(
            "search_incomplete: {stop_reason:?} before a verified plan, {} open branches, unresolved: {last}",
            frontier.pending,
        )).into());
    }
    let comparison = ranking.mode;
    let (mut plan, cost, runner_up) = ranking.finish();
    let optimal = stop_reason == StopReason::Exhausted;
    // Incomparable and symbolic totals cannot yield a numeric relative gap.
    let lower_bound = if comparison == ComparisonMode::Rows {
        cost.total.map(|total| if optimal { total } else { 0 })
    } else {
        None
    };
    let relative_gap = lower_bound
        .zip(cost.total)
        .and_then(|(lower, total)| (total > 0).then(|| (total - lower) as f64 / total as f64));
    plan.search = Some(SearchReport {
        status: if optimal {
            SearchStatus::Optimal
        } else {
            SearchStatus::BestFound
        },
        stop_reason,
        scope: SCOPE.into(),
        comparison,
        cost,
        runner_up,
        exclusions: exclusions.0.into_values().collect(),
        budget_ms: budget_ms.min(MAX_BUDGET_MS),
        first_us,
        elapsed_us: elapsed_us(started),
        attempts,
        feasible,
        expanded: frontier.expanded,
        pruned,
        pending: frontier.pending,
        peak_queue_bytes: frontier.peak,
        materialization_misses,
        lower_bound,
        relative_gap,
    });
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn nine_binary_requirements_match_the_full_product_without_repeating_prefixes() {
        let mut frontier = Frontier::default();
        let mut trial = Trial::default();
        let mut reached = BTreeSet::new();
        loop {
            let (attempt, mask) = with_trial(trial, || {
                let mut mask = 0;
                for property in 0..9 {
                    let key = format!("supplier:{property}");
                    let index = choose_for(key.clone(), 2).unwrap();
                    // A second consumer of the same field adds no choice.
                    assert_eq!(choose_for(key, 2).unwrap(), index);
                    mask |= index << property;
                }
                mask
            });
            assert!(reached.insert(mask));
            assert!(frontier.expand(attempt));
            let Some(next) = frontier.next() else { break };
            trial = next;
        }
        assert_eq!(reached, (0..512).collect());
        assert_eq!(frontier.expanded, 511);
        assert_eq!(frontier.pending, 0);
        assert_eq!(frontier.bytes, 0);
        assert!(!active());
    }

    #[test]
    fn a_computed_formula_opens_just_its_own_inputs() {
        let mut frontier = Frontier::default();
        let mut trial = Trial::default();
        let mut reached = BTreeSet::new();
        loop {
            let (attempt, solution) = with_trial(trial, || {
                let source = choose_for("read".into(), 3).unwrap();
                let input = match source {
                    0 => None,
                    1 => Some(choose_for("lookup".into(), 2).unwrap()),
                    _ => Some(choose_for("stage".into(), 3).unwrap()),
                };
                (source, input)
            });
            assert!(reached.insert(solution));
            assert!(frontier.expand(attempt));
            let Some(next) = frontier.next() else { break };
            trial = next;
        }
        assert_eq!(
            reached,
            BTreeSet::from([
                (0, None),
                (1, Some(0)),
                (1, Some(1)),
                (2, Some(0)),
                (2, Some(1)),
                (2, Some(2)),
            ])
        );
    }

    #[test]
    fn one_large_choice_keeps_a_single_cursor_and_starts_with_the_smallest_branch() {
        let mut frontier = Frontier::default();
        let mut trial = Trial::default();
        trial.choose("wide".into(), 1_000_000).unwrap();
        trial.choose("narrow".into(), 2).unwrap();
        assert!(frontier.expand(trial));
        assert_eq!(frontier.pending, 1_000_000);
        assert_eq!(frontier.queue.len(), 1);
        let mut next = frontier.next().unwrap();
        assert_eq!(next.choose("wide".into(), 1_000_000).unwrap(), 0);
        assert_eq!(next.choose("narrow".into(), 2).unwrap(), 1);
        assert_eq!(frontier.pending, 999_999);
    }

    #[test]
    fn no_time_before_the_first_plan_is_not_proof_of_missing_storage() {
        let store = Store::memory().unwrap();
        let result = plan(&store, Instant::now(), 0, || {
            panic!("deadline already expired")
        });
        assert!(
            matches!(result, Err(Failure::Error(CoreError::Invalid(message))) if message.starts_with("search_incomplete"))
        );
        assert!(!active());
        interrupt::check().unwrap();
    }

    fn executable() -> Result<Plan> {
        let query = super::super::Select::new(vec![crate::sql::Sql::int(1)]).query();
        Ok(Plan {
            relation: crate::sql::relation::normalize(&[], &query, &Default::default(), &[])?,
            parameters: vec![],
            result_columns: vec![],
            materializations: vec![],
            search: None,
        })
    }

    #[test]
    fn only_a_search_timeout_may_return_a_completed_candidate() {
        let store = Store::memory().unwrap();
        for completed in [1, 3] {
            let result = plan(&store, Instant::now(), 5000, || {
                if choose_for("read".into(), 5)? == completed {
                    return Err(CoreError::Limit(SEARCH_TIMEOUT.into()).into());
                }
                executable()
            })
            .map_err(Failure::into_error)
            .unwrap();
            assert!(result.relation.print().unwrap().contains('1'));
            let report = result.search.unwrap();
            assert!(report.best_found());
            assert_eq!(report.stop_reason, StopReason::Time);
            assert_eq!(report.feasible, completed);
            assert_eq!(report.attempts, completed + 1);
            assert_eq!(report.pending, 5 - completed);
            assert_eq!(report.runner_up.is_some(), completed > 1);
        }
        let result = plan(&store, Instant::now(), 5000, || {
            if choose_for("read".into(), 2)? == 1 {
                return Err(CoreError::Limit("mandatory".into()).into());
            }
            executable()
        });
        assert!(
            matches!(result, Err(Failure::Error(CoreError::Limit(message))) if message == "mandatory")
        );
    }

    #[test]
    fn retry_after_infeasible_branch_and_report_missing_demand() {
        let store = Store::memory().unwrap();
        for late in [false, true] {
            let result = plan(&store, Instant::now(), 5000, || {
                if choose_for("read".into(), 2)? == 0 {
                    return Err(super::super::recoveries::cyclic_recovery());
                }
                if late {
                    incomplete_demand();
                }
                executable()
            })
            .map_err(Failure::into_error)
            .unwrap();
            let report = result.search.unwrap();
            assert_eq!(report.best_found(), late);
            assert_eq!(report.feasible, 1);
            assert_eq!(report.exclusions[0].reason, "key");
            assert_eq!(report.pruned, 1);
            assert_eq!(report.pending, 0);
        }
    }
}
