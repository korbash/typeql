//! Whole-query physical search. A branch fixes a prefix of physical
//! decisions, not a set of covered columns. Only a fresh translation can
//! reveal the remaining choices, shared operations and hidden key reads.
//! All open branches have the safe lower bound zero. Break ties in FIFO
//! order, expanding the most constrained newly observed choices first.
use super::{
    context::{Alternatives, ChoiceKey},
    reuse::Plan,
    Attempt, Failure, QueryContext, Result,
};
use crate::interrupt::{self, SEARCH_TIMEOUT};
use crate::statistics::{
    cost::{ComparisonMode, PlanCost},
    search::{Exclusion, RunnerUp, SearchReport, SearchStatus, StopReason},
};
use crate::CoreError;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    mem::size_of,
    rc::Rc,
    time::{Duration, Instant},
};

const MAX_QUEUE_BYTES: usize = 16 << 20;
pub(super) const MAX_BUDGET_MS: u64 = 5000;
pub(super) const MAX_RETAINED_BYTES: usize = 64 << 20;
const MEMORY: &str = "physical search memory";
const SCOPE: &str = "One compatible recovery per population and one choice per record. Whole grouped stages, stored formulas or their inputs, enumerators and field suppliers. Normalized operations are charged once per shared execution.";

pub(super) fn effective_budget_ms(requested: u64) -> u64 {
    requested.min(MAX_BUDGET_MS)
}
pub(super) fn deadline(started: Instant, budget_ms: u64) -> Instant {
    let budget = Duration::from_millis(effective_budget_ms(budget_ms));
    // Admission and final SQL printing are outside the improvement deadline.
    started + budget - (budget / 10).min(Duration::from_millis(50))
}

#[derive(Clone, Debug)]
struct Step {
    key: Rc<ChoiceKey>,
    variants: Rc<Alternatives>,
    selected: usize,
    // Position in the branch prefix, independent of this pass's visit order.
    fixed_at: Option<usize>,
}

enum Retry {
    ShorterPrefix(usize),
    Changed(Conflict),
}

// The order here is only for exact cycle detection. It does not participate
// in the queue order or in ranking physical plans.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Conflict {
    replay_end: usize,
    key: Rc<ChoiceKey>,
    previous: Rc<Alternatives>,
    current: Alternatives,
}

#[derive(Default)]
pub(super) struct Trial {
    // A branch constrains an exact ordered list of alternatives. Its
    // decisions need not be visited in a provisional demand pass.
    replay: BTreeMap<Rc<ChoiceKey>, Step>,
    // A changed prerequisite invalidates its suffix for this reader pass.
    replay_end: usize,
    // A consumed, invalid suffix stays retired until reader requirements grow.
    retry_end: usize,
    pending: Option<Retry>,
    conflicts: BTreeSet<Conflict>,
    conflict_bytes: usize,
    // Only choices actually requested in the current pass enter this path.
    path: Vec<Step>,
    by_key: BTreeMap<Rc<ChoiceKey>, usize>,
    bytes: usize,
    misses: u64,
    exclusions: Exclusions,
}

impl Trial {
    fn new(path: Vec<Step>) -> Self {
        Self {
            bytes: path_bytes(&path),
            replay_end: path.len(),
            retry_end: path.len(),
            replay: path
                .into_iter()
                .enumerate()
                .map(|(index, mut step)| {
                    step.fixed_at = Some(index);
                    (step.key.clone(), step)
                })
                .collect(),
            ..Self::default()
        }
    }

    // Reader requirements only grow, and between reader changes the replay
    // prefix only shrinks. For a fixed pair, each distinct conflict can
    // justify a fresh pass once. Remember all of them to catch A -> B -> A.
    pub(super) fn retry(&mut self) -> std::result::Result<(), CoreError> {
        match self.pending.take() {
            Some(Retry::ShorterPrefix(end)) if end < self.replay_end => {
                self.reset_progress(end);
            }
            Some(Retry::Changed(conflict)) => {
                if self.conflicts.contains(&conflict) {
                    return Err(CoreError::Internal(format!(
                        "unstable physical choice {:?} repeatedly requested {:?} then {:?} in one pass",
                        conflict.key, conflict.previous, conflict.current
                    )));
                }
                self.conflict_bytes = self
                    .conflict_bytes
                    .saturating_add(step_bytes(&conflict.key))
                    .saturating_add(conflict.previous.bytes())
                    .saturating_add(conflict.current.bytes());
                self.conflicts.insert(conflict);
            }
            _ => {
                return Err(CoreError::Internal(
                    "physical retry without progress".into(),
                ))
            }
        }
        self.clear_path();
        if self.bytes > MAX_QUEUE_BYTES {
            return Err(CoreError::Limit(MEMORY.into()));
        }
        Ok(())
    }

    fn reset_progress(&mut self, end: usize) {
        self.retry_end = end;
        self.replay_end = end;
        self.conflicts.clear();
        self.conflict_bytes = 0;
    }

    pub(super) fn readers_grew(&mut self) {
        self.reset_progress(self.replay.len());
        self.clear_path();
    }

    pub(super) fn rebuild(&mut self) {
        // Discarding a draft alone is not progress.
        self.replay_end = self.retry_end;
        self.clear_path();
    }

    fn clear_path(&mut self) {
        self.path = Vec::new();
        self.by_key.clear();
        self.bytes = self
            .replay
            .values()
            .map(Step::bytes)
            .sum::<usize>()
            .saturating_add(self.conflict_bytes);
    }

    pub(super) fn choose(
        &mut self,
        key: ChoiceKey,
        variants: Alternatives,
    ) -> std::result::Result<usize, CoreError> {
        interrupt::check()?;
        if variants.len() == 0 {
            return Err(CoreError::Invalid("no eligible implementation".into()));
        }
        if let Some(&i) = self.by_key.get(&key) {
            let previous = &self.path[i];
            if *previous.variants == variants {
                return Ok(previous.selected);
            }
            // A previous decision may already have contributed dependencies.
            // Restart from its prerequisites, never reinterpret its ordinal.
            self.pending = Some(match previous.fixed_at {
                Some(position) => Retry::ShorterPrefix(position),
                None => Retry::Changed(Conflict {
                    replay_end: self.replay_end,
                    key: previous.key.clone(),
                    previous: previous.variants.clone(),
                    current: variants,
                }),
            });
            self.path.truncate(i);
            self.by_key.retain(|_, index| *index < i);
            return Err(CoreError::RetryPhysicalChoice {});
        }
        // A provisional pass can ask for [a,b] while the eventual demand
        // needs [b,a]. Keep the branch digit for the latter, but never
        // apply it to a different ordering or open siblings for the draft.
        let step = match self.confirmed(&key, &variants)? {
            Some(step) => step,
            None => {
                let step = Step {
                    key: Rc::new(key),
                    variants: Rc::new(variants),
                    selected: 0,
                    fixed_at: None,
                };
                self.bytes = self.bytes.saturating_add(step.bytes());
                if self.bytes > MAX_QUEUE_BYTES {
                    return Err(CoreError::Limit(MEMORY.into()));
                }
                step
            }
        };
        let selected = step.selected;
        self.by_key.insert(step.key.clone(), self.path.len());
        self.path.push(step);
        Ok(selected)
    }

    fn confirmed(
        &mut self,
        key: &ChoiceKey,
        variants: &Alternatives,
    ) -> std::result::Result<Option<Step>, CoreError> {
        let Some(step) = self.replay.get(key) else {
            return Ok(None);
        };
        let position = step.fixed_at.expect("a replay step has a prefix position");
        if position >= self.replay_end {
            return Ok(None);
        }
        if *step.variants == *variants {
            return Ok(Some(step.clone()));
        }
        // A later digit may have been used first. Rebuild under
        // the shorter prefix before consuming its dependencies.
        if self
            .path
            .iter()
            .any(|entry| entry.fixed_at.is_some_and(|i| i >= position))
        {
            self.pending = Some(Retry::ShorterPrefix(position));
            return Err(CoreError::RetryPhysicalChoice {});
        }
        self.replay_end = position;
        Ok(None)
    }

    pub(super) fn misses(&mut self, count: u64) {
        self.misses = self.misses.saturating_add(count);
    }
    pub(super) fn excluded_lag(&mut self, table: &str) {
        self.exclusions.add("freshness", table);
    }
}

fn step_bytes(key: &ChoiceKey) -> usize {
    key.bytes() + size_of::<Step>() * 2 + size_of::<usize>() * 10
}

impl Step {
    fn bytes(&self) -> usize {
        step_bytes(&self.key) + self.variants.bytes()
    }

    fn branches(&self) -> bool {
        self.fixed_at.is_none() && self.variants.len() > 1
    }
}

fn path_bytes(path: &[Step]) -> usize {
    path.iter().map(Step::bytes).sum()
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
    fn new(mut path: Vec<Step>) -> Self {
        // A newly discovered supplier can precede a replayed choice.
        // Keep every confirmed prerequisite in each child, preserving
        // encounter order among the new choices for the usual FIFO ties.
        path.sort_by_key(|step| step.fixed_at.unwrap_or(usize::MAX));
        let mut pivots = (0..path.len())
            .filter(|&i| path[i].branches())
            .collect::<Vec<_>>();
        pivots.sort_unstable_by_key(|&i| std::cmp::Reverse((path[i].variants.len(), i)));
        Self {
            bytes: path_bytes(&path) + 2 * size_of::<Self>(),
            path,
            pivots,
            next: 1,
        }
    }

    fn take(&mut self) -> Vec<Step> {
        let &i = self.pivots.last().unwrap();
        let mut prefix = self.path[..=i].to_vec();
        prefix[i].selected = self.next;
        self.next += 1;
        if self.next == prefix[i].variants.len() {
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
        let mut new = 0;
        for choice in trial.path.iter().filter(|step| step.branches()) {
            self.pending = self.pending.saturating_add(choice.variants.len() - 1);
            new += 1;
        }
        if new == 0 {
            return true;
        }
        self.expanded += new;
        let branches = Branches::new(trial.path);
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
    recipe: Vec<(Rc<ChoiceKey>, usize)>,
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
            .filter(|step| step.variants.len() > 1)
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
    request: QueryContext<'_>,
    mut attempt: impl FnMut(&Attempt<'_>) -> Result<Plan>,
) -> Result<Plan> {
    let QueryContext {
        store,
        started,
        budget_ms,
        deadline,
        ..
    } = request;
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
        let context = Attempt::new(request, Some(trial));
        let outcome = interrupt::with_search_deadline(deadline, || {
            interrupt::check()?;
            crate::sql::relation::with_interning(|| {
                // Normalization includes SQL printer preflight. Never keep
                // a partially built or unpriced alternative as fallback.
                let Some(plan) = context.accept_pass(attempt(&context))? else {
                    return Ok(None);
                };
                let bounds = crate::statistics::bounds::Bounds::new(store, request.statistics);
                let cost = plan.relation.cost(bounds)?;
                Ok(Some((plan, cost)))
            })
        });
        let mut observed = context.into_trial();
        // The improvement deadline is now out of scope. Mandatory
        // cancellation remains authoritative even if the trial timed out.
        interrupt::check()?;
        materialization_misses = materialization_misses.saturating_add(observed.misses);
        exclusions.merge(std::mem::take(&mut observed.exclusions));
        match outcome {
            Ok(None) => {
                observed.misses = 0;
                trial = observed;
                continue;
            }
            Ok(Some((plan, cost))) => {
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
        budget_ms,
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
    use super::super::Store;
    use super::*;
    fn key(name: &str) -> ChoiceKey {
        ChoiceKey::Enumerator(name.into())
    }
    fn variants(count: usize) -> Alternatives {
        Alternatives::Reads((0..count).collect())
    }
    fn request(store: &Store, ms: u64) -> QueryContext<'_> {
        QueryContext::new(store, Instant::now(), ms, Default::default())
    }

    #[test]
    fn recipe_order_is_stable_across_choice_families() {
        use super::super::materializations::Want;
        use crate::storage::CellId;
        let cell = CellId::fixture("f");
        let choices = [
            (ChoiceKey::Enumerator("r".into()), variants(2)),
            (ChoiceKey::Formula("r".into(), cell), Alternatives::Formula),
            (
                ChoiceKey::Group("p".into()),
                Alternatives::Groups(vec!["r".into()], true),
            ),
            (ChoiceKey::Population("r".into(), "p".into()), variants(2)),
            (
                ChoiceKey::Stage("p".into()),
                Alternatives::Stage {
                    binding: "r".into(),
                    image: "i".into(),
                },
            ),
            (
                ChoiceKey::Supplier("r".into(), Want::Cell(cell)),
                variants(2),
            ),
            (
                ChoiceKey::Supplier("r".into(), Want::Field("x".into())),
                variants(2),
            ),
            (
                ChoiceKey::Supplier("s".into(), Want::Cell(cell)),
                variants(2),
            ),
            (
                ChoiceKey::Recipe("r".into(), Want::Field("x".into()), 0),
                Alternatives::Recipes(vec![cell]),
            ),
            (
                ChoiceKey::Component(cell),
                Alternatives::Recipes(vec![cell]),
            ),
        ];
        assert!(choices.windows(2).all(|pair| pair[0].0 < pair[1].0));
        let mut trial = Trial::default();
        for (key, options) in choices {
            assert_eq!(trial.choose(key, options).unwrap(), 0);
        }
        assert_eq!(trial.path.len(), 10);
    }

    #[test]
    fn a_single_read_branches_only_on_distinct_recipes_and_replays_its_choice() {
        use super::super::materializations::Want;
        use crate::storage::CellId;
        let store = Store::memory().unwrap();
        let request = request(&store, 1000);
        let id = CellId::fixture("Deal.buyer.id");
        let alt = CellId::fixture("Deal.buyer.alternate");
        let want = Want::Field("buyer".into());
        let choose = |context: &Attempt<'_>, site, recipes: &[CellId]| {
            context
                .choose_recipe(
                    || ChoiceKey::Recipe("deals".into(), want.clone(), site),
                    recipes.iter().copied().map(Ok),
                )
                .unwrap()
        };
        let site = 0;
        let single = Attempt::new(request, Some(Trial::default()));
        assert_eq!(choose(&single, site, &[id]), Some(id));
        assert_eq!(choose(&single, site, &[id, id]), Some(id));
        assert!(single.into_trial().path.is_empty());

        let mut frontier = Frontier::default();
        let first = Attempt::new(request, Some(Trial::default()));
        assert_eq!(choose(&first, site, &[id, id, alt]), Some(id));
        assert!(frontier.expand(first.into_trial()));
        assert_eq!(frontier.pending, 1);
        let second = Attempt::new(request, Some(frontier.next().unwrap()));
        assert_eq!(choose(&second, site, &[id, alt]), Some(alt));
        assert_eq!(choose(&second, site, &[id, alt]), Some(alt));
        assert!(frontier.expand(second.into_trial()));
        assert!(frontier.next().is_none());
    }

    #[test]
    fn independent_components_can_mix_keys_without_prebuilding_a_product() {
        use crate::storage::CellId;
        let store = Store::memory().unwrap();
        let request = request(&store, 1000);
        let id = CellId::fixture("id");
        let alt = CellId::fixture("alternate");
        let mut frontier = Frontier::default();
        let mut plans = BTreeSet::new();
        let mut trial = Trial::default();
        loop {
            let context = Attempt::new(request, Some(trial));
            let component = |choice| {
                context
                    .choose_recipe(
                        || ChoiceKey::Component(choice),
                        [Ok(id), Ok(alt)].into_iter(),
                    )
                    .unwrap()
                    .unwrap()
            };
            let left = component(CellId::fixture("left"));
            let right = component(CellId::fixture("right"));
            assert_eq!(component(CellId::fixture("left")), left);
            assert!(plans.insert((left, right)));
            assert!(frontier.expand(context.into_trial()));
            let Some(next) = frontier.next() else { break };
            trial = next;
        }
        assert_eq!(plans.len(), 4);
    }

    #[test]
    fn ordered_identities_are_verified_even_for_singletons_and_replayed_digits() {
        for changed in [vec![3, 1], vec![1, 4], vec![1]] {
            let mut first = Trial::default();
            first.choose(key("fixed"), variants(2)).unwrap();
            first
                .choose(key("supplier"), Alternatives::Reads(vec![1, 3]))
                .unwrap();
            first.choose(key("dependent"), variants(2)).unwrap();
            first.path[1].selected = 1;
            let mut replay = Trial::new(first.path);
            replay.choose(key("fixed"), variants(2)).unwrap();
            assert_eq!(
                replay
                    .choose(key("supplier"), Alternatives::Reads(vec![1, 3]))
                    .unwrap(),
                1
            );
            let mismatch = replay.choose(key("supplier"), Alternatives::Reads(changed));
            assert!(matches!(mismatch, Err(CoreError::RetryPhysicalChoice {})));
            assert_eq!(replay.path.len(), 1);
        }
        let mut trial = Trial::default();
        trial
            .choose(key("r"), Alternatives::Reads(vec![2]))
            .unwrap();
        assert!(trial
            .choose(key("r"), Alternatives::Reads(vec![3]))
            .is_err());
    }

    #[test]
    fn replay_mismatch_withdraws_only_the_dependent_suffix_of_this_pass() {
        let mut first = Trial::default();
        for name in ["before", "a", "b"] {
            first.choose(key(name), variants(2)).unwrap();
            first.path.last_mut().unwrap().selected = 1;
        }
        let mut trial = Trial::new(first.path);
        assert_eq!(
            trial
                .choose(key("a"), Alternatives::Reads(vec![1, 0]))
                .unwrap(),
            0
        );
        // Even when encountered out of order, previously confirmed
        // prerequisites still apply, and inserted inputs do not move them.
        assert_eq!(trial.choose(key("new"), variants(2)).unwrap(), 0);
        assert_eq!(trial.choose(key("before"), variants(2)).unwrap(), 1);
        assert_eq!(trial.choose(key("b"), variants(2)).unwrap(), 0);
        trial.rebuild();
        for name in ["b", "before", "a"] {
            assert_eq!(trial.choose(key(name), variants(2)).unwrap(), 1);
        }
    }

    #[test]
    fn a_dependent_digit_read_first_is_retracted_without_forgetting_readers() {
        use super::super::scope::StageInput;
        let store = Store::memory().unwrap();
        let stage = StageInput::Group("stage".into());
        let measure = crate::storage::CellId::fixture("late");
        let mut first = Trial::default();
        first.choose(key("a"), variants(2)).unwrap();
        first.choose(key("b"), variants(2)).unwrap();
        first.path[1].selected = 1;
        let attempt = Attempt::new(request(&store, 5000), Some(Trial::new(first.path)));
        let mut passes = 0;
        let mut seen = Vec::new();
        let result = attempt.with_readers(|whole, late| {
            passes += 1;
            assert!(passes <= 4);
            if !whole.contains(&stage) {
                return Err(Failure::Uncovered(stage.clone()));
            }
            if !late.contains(&measure) {
                return Err(Failure::LateMeasure(measure));
            }
            let b = attempt.choose(key("b"), variants(2))?;
            seen.push(b);
            let a = attempt.choose_read(key("a"), &[1, 0])?;
            Ok((a, b))
        });
        assert!(matches!(result, Ok((0, 0))));
        assert_eq!(seen, [1, 0]);
        assert_eq!(passes, 4);
    }

    fn conflicting_choices(attempt: &Attempt<'_>, name: &str) -> Result<Plan> {
        attempt.choose_read(key(name), &[1, 2])?;
        attempt.choose_read(key(name), &[2, 1])?;
        executable()
    }

    #[test]
    fn contradictory_choices_do_not_restart_forever_in_either_loop() {
        let store = Store::memory().unwrap();
        for with_readers in [false, true] {
            for alternating in [false, true] {
                let mut passes = 0;
                let result = plan(request(&store, 5000), |attempt| {
                    let mut build = || {
                        passes += 1;
                        let name = if alternating && passes % 2 == 0 {
                            "second"
                        } else {
                            "first"
                        };
                        conflicting_choices(attempt, name)
                    };
                    if with_readers {
                        attempt.with_readers(|_, _| build())
                    } else {
                        build()
                    }
                });
                let error = result
                    .err()
                    .expect("contradictory physical choices")
                    .into_error();
                assert_eq!(error.code(), "internal");
                let diagnostic = error.to_string();
                for part in ["Enumerator", "first", "[1, 2]", "[2, 1]"] {
                    assert!(diagnostic.contains(part), "{diagnostic}");
                }
                assert_eq!(passes, if alternating { 3 } else { 2 });
            }
        }
    }

    #[test]
    fn dropping_the_draft_does_not_make_a_repeated_conflict_new() {
        let store = Store::memory().unwrap();
        let mut passes = 0;
        let result = plan(request(&store, 5000), |attempt| {
            passes += 1;
            attempt.rebuild();
            conflicting_choices(attempt, "r")
        });
        let error = result.err().expect("repeated conflict").into_error();
        assert_eq!(error.code(), "internal");
        assert_eq!(passes, 2);
    }

    #[test]
    fn resetting_a_draft_does_not_restore_a_rejected_prefix() {
        let store = Store::memory().unwrap();
        let mut first = Trial::default();
        first
            .choose(key("r"), Alternatives::Reads(vec![1, 2]))
            .unwrap();
        first.path[0].selected = 1;
        let attempt = Attempt::new(request(&store, 5000), Some(Trial::new(first.path)));
        let mut passes = 0;
        let result = attempt.with_readers(|_, _| {
            passes += 1;
            attempt.rebuild();
            conflicting_choices(&attempt, "r")
        });
        let error = result.err().expect("repeated conflict").into_error();
        assert_eq!(error.code(), "internal");
        assert!(error.to_string().contains("[2, 1]"));
        assert_eq!(passes, 3);
    }

    #[test]
    fn a_new_reader_allows_the_same_choices_to_be_reconsidered() {
        let store = Store::memory().unwrap();
        let measure = crate::storage::CellId::fixture("extra");
        let mut passes = 0;
        let result = plan(request(&store, 5000), |attempt| {
            attempt.with_readers(|_, late| {
                passes += 1;
                match passes {
                    1 | 3 => conflicting_choices(attempt, "r"),
                    2 => Err(Failure::LateMeasure(measure)),
                    _ => {
                        assert!(late.contains(&measure));
                        executable()
                    }
                }
            })
        })
        .map_err(Failure::into_error)
        .unwrap();
        assert_eq!(passes, 4);
        assert_eq!(result.search.unwrap().feasible, 1);
    }

    #[test]
    fn a_contradiction_after_a_successful_plan_is_still_a_defect() {
        let store = Store::memory().unwrap();
        let result = plan(request(&store, 5000), |attempt| {
            if attempt.choose_read(key("source"), &[0, 1])? == 0 {
                return executable();
            }
            conflicting_choices(attempt, "r")
        });
        assert_eq!(
            result
                .err()
                .expect("must not return a partial ranking")
                .into_error()
                .code(),
            "internal"
        );
    }

    #[test]
    fn ordinary_limits_cannot_be_interpreted_as_retries() {
        let store = Store::memory().unwrap();
        let mut passes = 0;
        let result = plan(request(&store, 5000), |attempt| {
            attempt.with_readers(|_, _| {
                passes += 1;
                Err(CoreError::Limit("physical alternatives changed".into()).into())
            })
        });
        assert!(
            matches!(result, Err(Failure::Error(CoreError::Limit(message))) if message == "physical alternatives changed")
        );
        assert_eq!(passes, 1);
    }

    #[test]
    fn changed_prerequisite_rebuilds_the_dependent_suffix_before_pricing() {
        let store = Store::memory().unwrap();
        let mut stale = true;
        let mut priced = Vec::new();
        let plan = plan(request(&store, 5000), |attempt| {
            if std::mem::take(&mut stale) {
                attempt.choose_read(key("r"), &[1, 2])?;
                attempt.choose_read(key("dependent"), &[3, 4])?;
            }
            let options = [2, 1];
            let supplier = attempt.choose_read(key("r"), &options)?;
            priced.push(options[supplier]);
            executable()
        })
        .map_err(Failure::into_error)
        .unwrap();
        assert_eq!(priced, [2, 1]);
        let report = plan.search.unwrap();
        assert_eq!(
            (report.attempts, report.feasible, report.expanded),
            (3, 2, 1)
        );
    }

    #[test]
    fn withdrawing_a_stored_stage_retires_its_suppliers_before_ranking() {
        let store = Store::memory().unwrap();
        let mut builds = 0;
        let result = plan(request(&store, 5000), |attempt| {
            assert!(attempt.stage_stored("group", "totals", "buyers")?);
            attempt.choose_read(key("totals"), &[4, 5])?;
            attempt.rebuild();
            builds += 1;
            executable()
        })
        .map_err(Failure::into_error)
        .unwrap();
        assert_eq!(builds, 1);
        let report = result.search.unwrap();
        assert_eq!(report.status, SearchStatus::Optimal);
        assert_eq!(
            (
                report.attempts,
                report.feasible,
                report.expanded,
                report.pending
            ),
            (1, 1, 0, 0)
        );
        assert!(report.runner_up.is_none());
    }

    #[test]
    fn a_replayed_choice_requires_confirmation_after_every_rebuild() {
        let store = Store::memory().unwrap();
        let mut first = Trial::default();
        first.choose(key("withdrawn"), variants(2)).unwrap();
        first.path[0].selected = 1;
        let attempt = Attempt::new(request(&store, 5000), Some(Trial::new(first.path)));
        assert_eq!(attempt.choose(key("withdrawn"), variants(2)).unwrap(), 1);
        attempt.rebuild();
        attempt.choose(key("active"), variants(2)).unwrap();
        let trial = attempt.into_trial();
        assert_eq!(trial.path.len(), 1);
        assert_eq!(*trial.path[0].key, key("active"));
        let mut frontier = Frontier::default();
        assert!(frontier.expand(trial));
        let mut next = frontier.next().unwrap();
        assert_eq!(next.choose(key("active"), variants(2)).unwrap(), 1);
        assert_eq!(next.choose(key("withdrawn"), variants(2)).unwrap(), 0);
    }

    #[test]
    fn cancellation_between_reader_passes_stops_before_another_choice() {
        let store = Store::memory().unwrap();
        let attempt = Attempt::new(request(&store, 5000), Some(Trial::default()));
        let mut passes = 0;
        let result = interrupt::cancel_after(0, || {
            attempt.with_readers::<()>(|_, _| {
                passes += 1;
                Err(Failure::LateMeasure(crate::storage::CellId::fixture(
                    "late",
                )))
            })
        });
        assert_eq!(passes, 1);
        assert!(
            matches!(result,Err(Failure::Error(CoreError::Limit(message))) if message==interrupt::CANCELLED)
        );
    }

    #[test]
    fn reordered_suppliers_replay_only_after_the_reader_is_covered() {
        use super::super::scope::StageInput;
        let store = Store::memory().unwrap();
        let stage = StageInput::Group("by buyer".into());
        let mut priced = Vec::new();
        let mut builds = 0;
        let result = plan(request(&store, 5000), |attempt| {
            attempt.with_readers(|whole, _| {
                builds += 1;
                assert!(builds <= 4, "a provisional ordering caused another restart");
                if !whole.contains(&stage) {
                    assert_eq!(attempt.choose_read(key("r"), &[1, 2])?, 0);
                    return Err(Failure::Uncovered(stage.clone()));
                }
                let options = [2, 1];
                let digit = attempt.choose_read(key("r"), &options)?;
                priced.push(options[digit]);
                executable()
            })
        })
        .map_err(Failure::into_error)
        .unwrap();
        assert_eq!(builds, 4);
        assert_eq!(priced, [2, 1]);
        let report = result.search.unwrap();
        assert_eq!(report.status, SearchStatus::Optimal);
        assert_eq!(
            (
                report.attempts,
                report.feasible,
                report.expanded,
                report.pending
            ),
            (2, 2, 1, 0)
        );
        assert!(report.runner_up.is_some());
    }

    #[test]
    fn reversed_provisional_visits_do_not_reopen_the_same_branch() {
        use super::super::scope::StageInput;
        let store = Store::memory().unwrap();
        let stage = StageInput::Group("by buyer".into());
        let mut priced = BTreeSet::new();
        let result = plan(request(&store, 5000), |attempt| {
            attempt.with_readers(|whole, _| {
                if !whole.contains(&stage) {
                    let b = attempt.choose_read(key("b"), &[3, 4])?;
                    attempt.choose_read(key("a"), &[1, 2])?;
                    // Any incompatible consumed digit must have been retried.
                    assert_eq!(b, 0);
                    return Err(Failure::Uncovered(stage.clone()));
                }
                let a = attempt.choose_read(key("a"), &[2, 1])?;
                let b = attempt.choose_read(key("b"), &[3, 4])?;
                assert!(priced.insert((a, b)));
                executable()
            })
        })
        .map_err(Failure::into_error)
        .unwrap();
        assert_eq!(priced, BTreeSet::from([(0, 0), (0, 1), (1, 0), (1, 1)]));
        let report = result.search.unwrap();
        assert_eq!(
            (
                report.attempts,
                report.feasible,
                report.expanded,
                report.pending
            ),
            (4, 4, 3, 0)
        );
    }

    #[test]
    fn newly_opened_inputs_keep_the_confirmed_branch_digit() {
        let store = Store::memory().unwrap();
        let mut priced = Vec::new();
        plan(request(&store, 5000), |attempt| {
            let digit = attempt.choose_read(key("r"), &[1, 2])?;
            attempt.rebuild();
            if digit == 1 {
                let input = attempt.choose_read(key("input"), &[3, 4])?;
                assert_eq!(attempt.choose_read(key("r"), &[1, 2])?, 1);
                priced.push((digit, Some(input)));
            } else {
                assert_eq!(attempt.choose_read(key("r"), &[1, 2])?, 0);
                priced.push((digit, None));
            }
            executable()
        })
        .map_err(Failure::into_error)
        .unwrap();
        assert_eq!(priced, [(0, None), (1, Some(0)), (1, Some(1))]);
    }

    #[test]
    fn nested_and_cancelled_requests_do_not_inherit_the_outer_trial() {
        let store = Store::memory().unwrap();
        let mut digits = vec![];
        let result = plan(request(&store, 5000), |outer| {
            let digit = outer.choose(key("r"), variants(2))?;
            digits.push(digit);
            let mut inner_digits = vec![];
            plan(request(&store, 5000), |inner| {
                inner_digits.push(inner.choose(key("r"), variants(3))?);
                executable()
            })?;
            assert_eq!(inner_digits, [0, 1, 2]);
            let cancelled = interrupt::cancel_after(0, || outer.choose(key("unused"), variants(2)));
            assert!(
                matches!(cancelled,Err(CoreError::Limit(message)) if message==interrupt::CANCELLED)
            );
            assert_eq!(outer.choose(key("r"), variants(2))?, digit);
            executable()
        })
        .map_err(Failure::into_error)
        .unwrap();
        assert_eq!(digits, [0, 1]);
        assert_eq!(result.search.unwrap().feasible, 2);
    }

    #[test]
    fn nine_binary_requirements_match_the_full_product_without_repeating_prefixes() {
        let mut frontier = Frontier::default();
        let mut trial = Trial::default();
        let mut reached = BTreeSet::new();
        loop {
            let mask = {
                let mut mask = 0;
                for property in 0..9 {
                    let key = format!("supplier:{property}");
                    let index = trial
                        .choose(ChoiceKey::Enumerator(key.clone()), variants(2))
                        .unwrap();
                    // A second consumer of the same field adds no choice.
                    assert_eq!(
                        trial
                            .choose(ChoiceKey::Enumerator(key), variants(2))
                            .unwrap(),
                        index
                    );
                    mask |= index << property;
                }
                mask
            };
            assert!(reached.insert(mask));
            assert!(frontier.expand(trial));
            let Some(next) = frontier.next() else { break };
            trial = next;
        }
        assert_eq!(reached, (0..512).collect());
        assert_eq!(frontier.expanded, 511);
        assert_eq!(frontier.pending, 0);
        assert_eq!(frontier.bytes, 0);
    }

    #[test]
    fn a_computed_formula_opens_just_its_own_inputs() {
        let mut frontier = Frontier::default();
        let mut trial = Trial::default();
        let mut reached = BTreeSet::new();
        loop {
            let solution = {
                let source = trial.choose(key("read"), variants(3)).unwrap();
                let input = match source {
                    0 => None,
                    1 => Some(trial.choose(key("lookup"), variants(2)).unwrap()),
                    _ => Some(trial.choose(key("stage"), variants(3)).unwrap()),
                };
                (source, input)
            };
            assert!(reached.insert(solution));
            assert!(frontier.expand(trial));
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
        trial.choose(key("wide"), variants(1_000_000)).unwrap();
        trial.choose(key("narrow"), variants(2)).unwrap();
        assert!(frontier.expand(trial));
        assert_eq!(frontier.pending, 1_000_000);
        assert_eq!(frontier.queue.len(), 1);
        let mut next = frontier.next().unwrap();
        assert_eq!(next.choose(key("wide"), variants(1_000_000)).unwrap(), 0);
        assert_eq!(next.choose(key("narrow"), variants(2)).unwrap(), 1);
        assert_eq!(frontier.pending, 999_999);
    }

    #[test]
    fn no_time_before_the_first_plan_is_not_proof_of_missing_storage() {
        let store = Store::memory().unwrap();
        let result = plan(request(&store, 0), |_| panic!("deadline already expired"));
        assert!(
            matches!(result, Err(Failure::Error(CoreError::Invalid(message))) if message.starts_with("search_incomplete"))
        );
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
            let result = plan(request(&store, 5000), |context| {
                if context.choose(key("read"), variants(5))? == completed {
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
        let result = plan(request(&store, 5000), |context| {
            if context.choose(key("read"), variants(2))? == 1 {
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
            let result = plan(request(&store, 5000), |context| {
                if context.choose(key("read"), variants(2))? == 0 {
                    return Err(super::super::recoveries::cyclic_recovery());
                }
                if late {
                    context.misses(1);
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
