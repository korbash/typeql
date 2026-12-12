//! Cancellation of the semantic work of one engine thread. Cancelling a request
//! interrupts execution (semantics §3.3), including Rust evaluation: the engine
//! installs its flag on its own thread and long evaluations check it.
use std::cell::{Cell, RefCell};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};

/// Failure text of interrupted semantic work. The attempt rolls back; nothing
/// is stored as a model diagnostic.
pub const CANCELLED: &str = "TypeQL request cancelled";

/// Maximum charged semantic operations in one engine request.
const ENGINE_WORK_BUDGET: usize = 1 << 22;
const SQL_PLAN_WORK_BUDGET: usize = 1 << 26;

fn planning_work_budget() -> usize {
    static BUDGET: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *BUDGET.get_or_init(|| {
        std::env::var("TYPEQL_SQL_PLAN_WORK_BUDGET")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(SQL_PLAN_WORK_BUDGET)
            .min(SQL_PLAN_WORK_BUDGET)
    })
}

/// The allowance of one request. `TYPEQL_ENGINE_WORK_BUDGET` can only lower
/// it, so a test reaches the limit with a small model.
fn engine_work_budget() -> usize {
    static BUDGET: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *BUDGET.get_or_init(|| {
        std::env::var("TYPEQL_ENGINE_WORK_BUDGET")
            .ok()
            .and_then(|value| value.parse().ok())
            .map_or(ENGINE_WORK_BUDGET, |budget: usize| {
                budget.min(ENGINE_WORK_BUDGET)
            })
    })
}

fn budget_message(planning: bool) -> String {
    format!(
        "TypeQL {} work budget of {} operations exhausted",
        if planning { "SQL plan" } else { "engine" },
        if planning {
            planning_work_budget()
        } else {
            engine_work_budget()
        }
    )
}

pub(crate) fn sql_output_limit_message() -> String {
    let limit = typeql_protocol::protocol::MAX_MESSAGE_BYTES;
    format!("TypeQL SQL output exceeds the {limit} byte message limit")
}

/// Whether work stopped at a budget or at the SQL output limit.
pub(crate) fn exhausted(error: &crate::CoreError) -> bool {
    matches!(error, crate::CoreError::Limit(message) | crate::CoreError::LocatedLimit { message, .. }
        if *message == budget_message(false) || *message == budget_message(true)
            || *message == sql_output_limit_message())
}

thread_local! {
    static REMAINING: Cell<Option<usize>> = const { Cell::new(None) };
    static PLAN_REMAINING: Cell<Option<usize>> = const { Cell::new(None) };
    static FLAG: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
    static WORK_COUNTERS: RefCell<Option<WorkCounters>> = const { RefCell::new(None) };
}

/// Work that a structural regression probe can attribute to one saved model.
#[derive(Clone, Copy)]
pub enum WorkKind {
    SqlNodes,
    SqlInternRequests,
    SqlDemandNodes,
    SqlRegionSteps,
    SqlReadinessSteps,
    SqlPlanSteps,
    SqlPrintedNodes,
    SqlTranslations,
    SqlTypeRestrictions,
    UnreadCteColumns,
    RecoveryPairs,
    PopulationKeys,
    Conjuncts,
    MatchingTests,
    EngineSteps,
    ModuleSchedule,
    FactorySourceTransfers,
    CellWaveVisits,
    NameCycleVisits,
    TypeIdentities,
    SqlTypeIdentities,
    InvertibilityProofs,
    RecoveryTerms,
    SourceRecipes,
    /// Reads of a restricted stage input that the restriction did not
    /// cover; each replans the query with that stage whole.
    ReaderConditionMisses,
    /// Stage inputs built with the restriction of their readers.
    RestrictedStageInputs,
    /// Properties of a recovery record read that the demand pass did not
    /// foresee; each is served without planning again.
    MaterializationMisses,
}

/// One measured phase of a single saved project. A cold start or a phase
/// without an owner transaction has no non-empty graph to compare against.
#[derive(Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct CellWork {
    pub graph_before: Option<usize>,
    /// Old cells scheduled in a wave, collected or evaluated for publication.
    pub touched_before: Option<usize>,
    /// Completed evaluations of saved formulas against CURRENT_CELLS.
    /// Temporary CASE and SQL overlays have different contexts and are excluded.
    pub evaluations: usize,
    pub unique_evaluations: usize,
    /// Reused saved results in declaration and wave evaluation.
    pub cache_hits: usize,
}

#[derive(Default)]
pub(crate) struct CellTrace {
    pub(crate) before: Option<crate::storage::CellGraph>,
    // One entry per affected cell. True if evaluated at least once.
    affected: std::collections::HashMap<crate::storage::CellId, bool>,
    work: CellWork,
}

impl CellTrace {
    pub(crate) fn touch(&mut self, id: crate::storage::CellId) {
        self.affected.entry(id).or_insert(false);
    }

    pub(crate) fn evaluated(&mut self, id: crate::storage::CellId) {
        self.work.evaluations += 1;
        if self.affected.insert(id, true) != Some(true) {
            self.work.unique_evaluations += 1;
        }
    }

    pub(crate) fn hit(&mut self) {
        self.work.cache_hits += 1;
    }
}

#[inline]
pub(crate) fn observe_cells(observe: impl FnOnce(&mut CellTrace)) {
    WORK_COUNTERS.with(|current| {
        if let Some(trace) = current.borrow().as_ref().and_then(|work| work.cells.as_ref()) {
            observe(&mut trace.lock().unwrap());
        }
    });
}

#[derive(Clone, Default)]
pub struct WorkCounters {
    cells: Option<Arc<std::sync::Mutex<CellTrace>>>,
    counters: Arc<[AtomicU64; WorkKind::MaterializationMisses as usize + 1]>,
    /// The check mode of a probe: every record with alternatives takes its
    /// k-th minimal covering set of tables instead of the cheapest.
    forced_choice: Option<usize>,
    /// Whether the choice of tables lists every minimal covering set (the
    /// alternatives of a forced choice) rather than stopping at the cheapest.
    every_choice: bool,
}

impl WorkCounters {
    /// Opt in before starting the owner of one project. The probe shares
    /// the first immutable graph of each phase until take_cells releases it.
    pub fn with_cells() -> Self {
        Self {
            cells: Some(Default::default()),
            ..Self::default()
        }
    }

    /// Drain only cell observations after a request has completed. Ordinary
    /// work counters remain cumulative. No scan of the input graph is needed.
    pub fn take_cells(&self) -> CellWork {
        let Some(trace) = &self.cells else {
            return CellWork::default();
        };
        let mut phase = std::mem::take(&mut *trace.lock().unwrap());
        if let Some(graph) = phase.before.filter(|graph| !graph.is_empty()) {
            phase.work.graph_before = Some(graph.len());
            phase.work.touched_before = Some(
                phase
                    .affected
                    .keys()
                    .filter(|id| graph.contains_key(*id))
                    .count(),
            );
        }
        phase.work
    }

    pub fn current() -> Option<Self> {
        WORK_COUNTERS.with(|current| current.borrow().clone())
    }

    /// Counters of a probe run that forces the `k`-th choice of tables.
    pub fn forcing_choice(k: usize) -> Self {
        Self { forced_choice: Some(k), every_choice: true, ..Self::default() }
    }

    /// Counters of a probe run whose explanation lists every alternative
    /// choice of tables.
    pub fn listing_choices() -> Self {
        Self { every_choice: true, ..Self::default() }
    }

    pub fn count(&self, kind: WorkKind) -> u64 {
        self.counters[kind as usize].load(Ordering::Relaxed)
    }

    pub fn enter(&self) -> impl Drop {
        struct Restore {
            previous: Option<WorkCounters>,
            _thread: std::marker::PhantomData<*const ()>,
        }
        impl Drop for Restore {
            fn drop(&mut self) {
                WORK_COUNTERS.with(|current| *current.borrow_mut() = self.previous.take());
            }
        }
        Restore {
            previous: WORK_COUNTERS.with(|current| current.replace(Some(self.clone()))),
            _thread: std::marker::PhantomData,
        }
    }
}

/// The forced choice of tables of the current probe run, if any, and
/// whether every alternative choice is listed.
pub(crate) fn choice_mode() -> (Option<usize>, bool) {
    WORK_COUNTERS.with(|current| match current.borrow().as_ref() {
        Some(counters) => (counters.forced_choice, counters.every_choice),
        None => (None, false),
    })
}

pub(crate) fn count_work(kind: WorkKind) {
    count_work_units(kind, 1);
}

pub(crate) fn count_planning_work(kind: WorkKind) {
    if PLAN_REMAINING.get().is_some() {
        count_work(kind);
    }
}

pub(crate) fn count_type_identity() {
    count_work(if PLAN_REMAINING.get().is_some() {
        WorkKind::SqlTypeIdentities
    } else {
        WorkKind::TypeIdentities
    });
}

pub(crate) fn count_work_units(kind: WorkKind, units: u64) {
    WORK_COUNTERS.with(|current| {
        if let Some(counters) = current.borrow().as_ref() {
            counters.counters[kind as usize].fetch_add(units, Ordering::Relaxed);
        }
    });
}

/// Semantic work on the calling thread stops once `flag` is set.
pub fn install(flag: Arc<AtomicBool>) {
    FLAG.with(|current| *current.borrow_mut() = Some(flag));
}

/// Apply a deterministic work allowance while handling one semantic request.
pub fn with_work_budget<T>(request: impl FnOnce() -> T) -> T {
    with_budget(&REMAINING, engine_work_budget(), || {
        let result = request();
        if let Some(counters) = WorkCounters::current() {
            if let Some(work) = work_used() {
                counters.counters[WorkKind::EngineSteps as usize].fetch_add(work as u64, Ordering::Relaxed);
            }
        }
        static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *TRACE.get_or_init(|| std::env::var_os("TYPEQL_STORAGE_TRACE").is_some()) {
            if let Some(work) = work_used().filter(|work| *work > 0) {
                eprintln!("typeql-engine-work: {work}");
            }
        }
        result
    })
}

/// One translation allowance covers SQL visits and the proof steps requested
/// by translation. The declaration allowance and emitted byte count are separate.
pub(crate) fn with_planning_budget<T>(request: impl FnOnce() -> T) -> T {
    let budget = planning_work_budget();
    with_budget(&PLAN_REMAINING, budget, || {
        let result = request();
        if let Some(remaining) = PLAN_REMAINING.get() {
            count_work_units(WorkKind::SqlPlanSteps, (budget - remaining) as u64);
        }
        result
    })
}

fn with_budget<T>(
    remaining: &'static std::thread::LocalKey<Cell<Option<usize>>>,
    budget: usize,
    request: impl FnOnce() -> T,
) -> T {
    struct Restore(
        &'static std::thread::LocalKey<Cell<Option<usize>>>,
        Option<usize>,
    );
    impl Drop for Restore {
        fn drop(&mut self) {
            self.0.set(self.1);
        }
    }

    let _restore = Restore(remaining, remaining.replace(Some(budget)));
    request()
}

pub(crate) fn check() -> Result<(), crate::CoreError> {
    charge(1)
}

#[cfg(test)]
pub(crate) fn with_test_plan_budget<T>(budget: usize, request: impl FnOnce() -> T) -> T {
    with_budget(&PLAN_REMAINING, budget, request)
}

#[cfg(test)]
pub(crate) fn measured_work<T>(request: impl FnOnce() -> T) -> (T, usize) {
    with_work_budget(|| {
        let result = request();
        (result, work_used().unwrap())
    })
}

pub(crate) fn work_used() -> Option<usize> {
    REMAINING
        .get()
        .map(|remaining| engine_work_budget() - remaining)
}

pub(crate) fn charge(work: usize) -> Result<(), crate::CoreError> {
    if PLAN_REMAINING.get().is_some() {
        spend(&PLAN_REMAINING, work, true)
    } else {
        spend(&REMAINING, work, false)
    }
}

pub(crate) fn planning_charge(work: usize) -> Result<(), crate::CoreError> {
    spend(&PLAN_REMAINING, work, true)
}

/// Reject an expansion that cannot fit before allocating its SQL text.
pub(crate) fn check_plan_capacity(work: usize) -> Result<(), crate::CoreError> {
    planning_charge(0)?;
    if PLAN_REMAINING.get().is_some_and(|remaining| work > remaining) {
        return Err(crate::CoreError::Limit(budget_message(true)));
    }
    Ok(())
}

fn spend(
    remaining: &'static std::thread::LocalKey<Cell<Option<usize>>>,
    work: usize,
    planning: bool,
) -> Result<(), crate::CoreError> {
    let cancelled = FLAG.with(|current| {
        current
            .borrow()
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
    });
    if cancelled {
        return Err(crate::CoreError::Limit(CANCELLED.into()));
    }
    remaining.with(|remaining| match remaining.get() {
        None => Ok(()),
        Some(available) if available < work => {
            Err(crate::CoreError::Limit(budget_message(planning)))
        }
        Some(available) => {
            remaining.set(Some(available - work));
            Ok(())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translation_owns_its_proof_work_and_preserves_the_declaration_allowance() {
        with_work_budget(|| {
            REMAINING.set(Some(0));
            with_planning_budget(|| {
                charge(1).unwrap();
                planning_charge(1).unwrap();
                PLAN_REMAINING.set(Some(0));
                assert!(charge(1).is_err());
                let error = planning_charge(1).unwrap_err();
                assert!(exhausted(&error));
                assert!(matches!(error, crate::CoreError::Limit(_)));
            });
            assert_eq!(REMAINING.get(), Some(0));
            assert_eq!(PLAN_REMAINING.get(), None);
        });
        assert_eq!(REMAINING.get(), None);
    }

    #[test]
    fn a_work_budget_is_local_to_one_request() {
        assert_eq!(REMAINING.get(), None);
        with_work_budget(|| {
            REMAINING.set(Some(1));
            check().unwrap();
            assert!(matches!(check(), Err(crate::CoreError::Limit(_))));
            with_work_budget(|| check().unwrap());
            assert!(matches!(check(), Err(crate::CoreError::Limit(_))));
        });
        assert_eq!(REMAINING.get(), None);
        check().unwrap();
    }
}
