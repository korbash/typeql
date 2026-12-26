//! Cancellation of the semantic work of one engine thread. Cancelling a request
//! interrupts execution (semantics §3.3), including Rust evaluation: the engine
//! installs its flag on its own thread and long evaluations check it.
use std::cell::{Cell, RefCell};
use std::time::Instant;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};

/// Failure text of interrupted semantic work. The attempt rolls back; nothing
/// is stored as a model diagnostic.
pub const CANCELLED: &str = "TypeQL request cancelled";

pub(crate) fn sql_output_limit_message() -> String {
    let limit = typeql_protocol::protocol::MAX_MESSAGE_BYTES;
    format!("TypeQL SQL output exceeds the {limit} byte message limit")
}

pub(crate) fn sql_output_too_large(error: &crate::CoreError) -> bool {
    matches!(error, crate::CoreError::Limit(message) | crate::CoreError::LocatedLimit { message, .. }
        if *message == sql_output_limit_message())
}

pub(crate) const SEARCH_TIMEOUT: &str = "TypeQL optional search timed out";

thread_local! {
    static PLANNING: Cell<bool> = const { Cell::new(false) };
    static STEPS: Cell<Option<usize>> = const { Cell::new(None) };
    static SEARCH_DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
    #[cfg(test)]
    static CANCEL_AFTER: Cell<Option<usize>> = const { Cell::new(None) };
    static FLAG: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
    static WORK_COUNTERS: RefCell<Option<WorkCounters>> = const { RefCell::new(None) };
    static TIMING: Cell<bool> = const { Cell::new(false) };
    static ACTIVE: Cell<Option<(Phase, Instant)>> = const { Cell::new(None) };
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Phase {
    Projection,
    Planning,
    Demand,
    Choice,
    Translation,
    Stages,
    LowerRows,
    Flatten,
    Relational,
    Printing,
    Evaluation,
    Proof,
    SourceInventory,
    PlanLookup,
}

const PHASE_COUNT: usize = Phase::PlanLookup as usize + 1;
type Timings = [AtomicU64; PHASE_COUNT];

impl Phase {
    const NAMES: [(Self, &'static str); PHASE_COUNT] = [
        (Self::Projection, "projection"),
        (Self::Planning, "planning"),
        (Self::Demand, "demand"),
        (Self::Choice, "choice"),
        (Self::Translation, "translation"),
        (Self::Stages, "stages"),
        (Self::LowerRows, "lower_rows"),
        (Self::Flatten, "flatten"),
        (Self::Relational, "relational"),
        (Self::Printing, "printing"),
        (Self::Evaluation, "evaluation"),
        (Self::Proof, "proof"),
        (Self::SourceInventory, "source_inventory"),
        (Self::PlanLookup, "plan_lookup"),
    ];

    /// One clock per engine thread. A nested phase suspends its caller,
    /// including across early returns. Direct recursion needs no clock read.
    #[inline]
    pub(crate) fn enter(self) -> Option<impl Drop> {
        struct Resume(Option<Phase>, std::marker::PhantomData<*const ()>);
        impl Drop for Resume {
            fn drop(&mut self) {
                switch_phase(self.0);
            }
        }
        let change = TIMING.get() && ACTIVE.get().map(|(phase, _)| phase) != Some(self);
        change.then(|| Resume(switch_phase(Some(self)), std::marker::PhantomData))
    }
}

fn switch_phase(next: Option<Phase>) -> Option<Phase> {
    let now = Instant::now();
    let (phase, start) = ACTIVE.replace(next.map(|phase| (phase, now)))?;
    let ns = now.duration_since(start).as_nanos() as u64;
    WORK_COUNTERS.with(|current| {
        if let Some(timings) = current.borrow().as_ref().and_then(|work| work.timings.as_ref()) {
            timings[phase as usize].fetch_add(ns, Ordering::Relaxed);
        }
    });
    Some(phase)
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
    /// Successful fresh prints from a previously normalized plan.
    SqlPlanHits,
    /// Completed plans admitted to the live model's bounded pool.
    SqlPlanStores,
    /// Estimated retained bytes of completed plans before admission.
    SqlPlanBytes,
    SqlPrintedNodes,
    SqlTranslations,
    SqlTypeRestrictions,
    UnreadCteColumns,
    RecoveryPairs,
    PopulationKeys,
    Conjuncts,
    MatchingTests,
    EngineSteps,
    /// Directories and entries examined at saved-source barriers, including
    /// non-Lua entries. These do not imply a file content read.
    SourceDirectories,
    SourceEntries,
    /// File bodies read to journal a digest or load Lua for rebuilding.
    SavedHashReads,
    SavedSourceReads,
    ModuleSchedule,
    /// Ready modules parked behind a pending provider of their saved execution.
    ModuleHolds,
    /// Full scans of the modules table, point lookups (including misses),
    /// and actual row decodes from either access path.
    ModuleScans,
    ModuleLookups,
    ModuleDecodes,
    /// Cell IDs retained across local and shared diagnostic origin sets.
    DiagnosticOrigins,
    FactorySourceTransfers,
    CellWaveVisits,
    NameCycleVisits,
    TypeIdentities,
    SqlTypeIdentities,
    InvertibilityProofs,
    /// Local formulas including synthetic predicates and discarded refinements.
    TemporaryEvaluations,
    TemporaryStoredHits,
    TemporaryLocalHits,
    /// Exact immutable roots still owned by another live projection.
    TemporaryRetainedHits,
    RecoveryTerms,
    SourceRecipes,
    /// Scopes retained while enumerating populations, including nested inputs.
    #[cfg(test)]
    PopulationScopes,
    /// Population visits in the reader-demand pass after memo lookup.
    #[cfg(test)]
    PopulationDemandWalks,
    /// Predicate references copied into population keys, scopes and readers.
    #[cfg(test)]
    PopulationConditions,
    /// Distinct record/read pairs passed to physical formula selection.
    #[cfg(test)]
    RecoveredRowBindings,
    StageDepths,
    MetricOrigins,
    GroupRecipes,
    CellAccesses,
    /// TypeOf, InputsIn and Fits requests, including recursive questions.
    TypeQuestions,
    InputQuestions,
    FitQuestions,
    /// Initial and refined inference contexts, excluding plain clones.
    InferenceContexts,
    /// Logical rows read from cells.formulas and cells.results. Looking
    /// up a cell in the live graph performs no table read.
    FormulaReads,
    ResultReads,
    /// Successful insert and remove calls, including staged operations
    /// that a later change supersedes or a transaction rolls back.
    FormulaWrites,
    ResultWrites,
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
    /// Completed evaluations of saved formulas against the builder's graph.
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

#[derive(Clone)]
pub struct WorkCounters {
    cells: Option<Arc<std::sync::Mutex<CellTrace>>>,
    timings: Option<Arc<Timings>>,
    counters: Arc<[AtomicU64; WorkKind::MaterializationMisses as usize + 1]>,
    /// The check mode of a probe: every record with alternatives takes its
    /// k-th minimal covering set of tables instead of the cheapest.
    forced_choice: Option<usize>,
    /// Whether the choice of tables lists every minimal covering set (the
    /// alternatives of a forced choice) rather than stopping at the cheapest.
    every_choice: bool,
}

impl Default for WorkCounters {
    fn default() -> Self {
        Self {
            cells: None,
            timings: None,
            counters: Arc::new(std::array::from_fn(|_| AtomicU64::new(0))),
            forced_choice: None,
            every_choice: false,
        }
    }
}

impl WorkCounters {
    /// Opt in before sharing the counters with the engine thread.
    pub fn with_timings(mut self) -> Self {
        self.timings = Some(Default::default());
        self
    }

    /// Drain exclusive elapsed nanoseconds after a request. Uninstrumented
    /// work outside a phase is excluded. Parallel threads contribute separately.
    pub fn take_timings(&self) -> std::collections::BTreeMap<&'static str, u64> {
        let Some(timings) = &self.timings else {
            return Default::default();
        };
        Phase::NAMES
            .into_iter()
            .map(|(phase, name)| (name, timings[phase as usize].swap(0, Ordering::Relaxed)))
            .collect()
    }

    /// Opt in before starting the owner of one project. The probe shares
    /// the first immutable graph of each phase until take_cells releases it.
    pub fn with_cells() -> Self {
        Self {
            cells: Some(Default::default()),
            ..Self::default()
        }
    }

    /// Drain only cell observations after a request has completed. Ordinary
    /// work counters remain cumulative. Count only definitions in the saved
    /// graph when the probe drains its trace, outside the measured request.
    pub fn take_cells(&self) -> CellWork {
        let Some(trace) = &self.cells else {
            return CellWork::default();
        };
        let mut phase = std::mem::take(&mut *trace.lock().unwrap());
        if let Some(graph) = phase.before.filter(|graph| !graph.is_empty()) {
            phase.work.graph_before = Some(
                graph.values().filter(|cell| cell.resolved.get().is_none()).count(),
            );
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
            phase: Option<Phase>,
            _thread: std::marker::PhantomData<*const ()>,
        }
        impl Drop for Restore {
            fn drop(&mut self) {
                TIMING.set(self.previous.as_ref().is_some_and(|work| work.timings.is_some()));
                WORK_COUNTERS.with(|current| *current.borrow_mut() = self.previous.take());
                if self.phase.is_some() {
                    switch_phase(self.phase);
                }
            }
        }
        Restore {
            phase: if TIMING.replace(self.timings.is_some()) {
                switch_phase(None)
            } else {
                None
            },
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

/// Attribute even an incomplete scan to the calling probe. Aggregate locally
/// to avoid an atomic operation for every entry of an unrelated directory.
pub fn measure_source_inventory<T>(scan: impl FnOnce(&mut u64, &mut u64) -> T) -> T {
    let _phase = Phase::SourceInventory.enter();
    let (mut directories, mut entries) = (0, 0);
    let result = scan(&mut directories, &mut entries);
    count_work_units(WorkKind::SourceDirectories, directories);
    count_work_units(WorkKind::SourceEntries, entries);
    result
}

pub(crate) fn count_work(kind: WorkKind) {
    count_work_units(kind, 1);
}

pub(crate) fn count_planning_work(kind: WorkKind) {
    if PLANNING.get() {
        count_work(kind);
    }
}

pub(crate) fn count_type_identity() {
    count_work(if PLANNING.get() {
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

fn scoped<T: Copy + 'static, R>(
    slot: &'static std::thread::LocalKey<Cell<T>>,
    value: T,
    action: impl FnOnce() -> R,
) -> R {
    struct Restore<T: Copy + 'static>(&'static std::thread::LocalKey<Cell<T>>, T);
    impl<T: Copy> Drop for Restore<T> {
        fn drop(&mut self) {
            self.0.set(self.1);
        }
    }
    let _restore = Restore(slot, slot.replace(value));
    action()
}

/// Only optional search installs a deadline. An inner search cannot extend it.
pub(crate) fn with_search_deadline<T>(deadline: Instant, action: impl FnOnce() -> T) -> T {
    let end = SEARCH_DEADLINE.get().map_or(deadline, |outer| deadline.min(outer));
    scoped(&SEARCH_DEADLINE, Some(end), action)
}

pub(crate) fn storage_trace() -> bool {
    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TRACE.get_or_init(|| std::env::var_os("TYPEQL_STORAGE_TRACE").is_some())
}

/// Count locally when requested. An unmeasured request only polls for
/// interruption. SQL owns proof work during translation and printing.
fn measure<T>(planning: bool, action: impl FnOnce() -> T) -> T {
    let trace = !planning && storage_trace();
    let measure = trace || WORK_COUNTERS.with(|current| current.borrow().is_some());
    scoped(&PLANNING, planning, || scoped(&STEPS, measure.then_some(0), || {
        let result = action();
        if let Some(steps) = STEPS.get() {
            let kind = if planning { WorkKind::SqlPlanSteps } else { WorkKind::EngineSteps };
            count_work_units(kind, steps as u64);
            if trace && steps > 0 {
                eprintln!("typeql-engine-work: {steps}");
            }
        }
        result
    }))
}

pub fn with_engine_work<T>(request: impl FnOnce() -> T) -> T {
    measure(false, request)
}

pub(crate) fn with_planning_work<T>(request: impl FnOnce() -> T) -> T {
    measure(true, request)
}

#[cfg(test)]
pub(crate) fn measured_work<T>(request: impl FnOnce() -> T) -> (T, usize) {
    scoped(&STEPS, Some(0), || (request(), STEPS.get().unwrap()))
}

#[cfg(test)]
pub(crate) fn measured_plan<T>(request: impl FnOnce() -> T) -> (T, usize) {
    scoped(&PLANNING, true, || measured_work(request))
}

/// Inject cancellation after a deterministic amount of work, including
/// inside traversals that would otherwise expand a large test fixture.
#[cfg(test)]
pub(crate) fn cancel_after<T>(steps: usize, request: impl FnOnce() -> T) -> T {
    scoped(&CANCEL_AFTER, Some(steps), request)
}

pub(crate) fn check() -> Result<(), crate::CoreError> {
    charge(1)
}

pub(crate) fn charge(work: usize) -> Result<(), crate::CoreError> {
    spend(work, false)
}

pub(crate) fn planning_charge(work: usize) -> Result<(), crate::CoreError> {
    spend(work, true)
}

fn spend(work: usize, sql_only: bool) -> Result<(), crate::CoreError> {
    poll()?;
    #[cfg(test)]
    if let Some(left) = CANCEL_AFTER.get() {
        if work > left {
            return Err(crate::CoreError::Limit(CANCELLED.into()));
        }
        CANCEL_AFTER.set(Some(left - work));
    }
    if let Some(steps) = STEPS.get() {
        if !sql_only || PLANNING.get() {
            STEPS.set(Some(steps.saturating_add(work)));
        }
    }
    Ok(())
}

pub(crate) fn poll() -> Result<(), crate::CoreError> {
    let cancelled = FLAG.with(|current| {
        current
            .borrow()
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
    });
    if cancelled {
        return Err(crate::CoreError::Limit(CANCELLED.into()));
    }
    if SEARCH_DEADLINE.get().is_some_and(|deadline| Instant::now() >= deadline) {
        return Err(crate::CoreError::Limit(SEARCH_TIMEOUT.into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase_time_is_exclusive_and_drained_even_after_an_error() {
        let work = WorkCounters::default().with_timings();
        let _scope = work.enter();
        let outer = Phase::Demand.enter();
        let start = ACTIVE.get().unwrap().1;
        let failure = || -> Result<(), crate::CoreError> {
            let _inner = Phase::Evaluation.enter();
            assert!(matches!(ACTIVE.get(), Some((Phase::Evaluation, _))));
            assert!(Phase::Evaluation.enter().is_none());
            cancel_after(0, || planning_charge(1))
        };
        assert!(failure().is_err());
        let (phase, resumed) = ACTIVE.get().unwrap();
        assert!(phase == Phase::Demand);
        drop(outer);
        let end = Instant::now();
        assert!(ACTIVE.get().is_none());
        let ns = work.clone().take_timings();
        assert_eq!(ns.len(), PHASE_COUNT);
        assert!(ns["evaluation"] <= (resumed - start).as_nanos() as u64);
        assert!(ns["evaluation"] + ns["demand"] <= (end - start).as_nanos() as u64);
        assert!(work.take_timings().values().all(|&n| n == 0));
    }

    #[test]
    fn timing_is_opt_in_and_restored_across_counter_scopes() {
        let work = WorkCounters::default().with_timings();
        let _scope = work.enter();
        let _outer = Phase::Translation.enter();
        {
            let plain = WorkCounters::default();
            let _scope = plain.enter();
            assert!(ACTIVE.get().is_none());
            assert!(Phase::Proof.enter().is_none());
            assert!(plain.take_timings().is_empty());
        }
        assert!(matches!(ACTIVE.get(), Some((Phase::Translation, _))));
    }

    #[test]
    fn translation_owns_its_proof_work_without_limiting_either_counter() {
        let work = WorkCounters::default();
        let _scope = work.enter();
        with_engine_work(|| {
            charge(1 << 23).unwrap();
            with_planning_work(|| {
                check().unwrap();
                planning_charge(1 << 27).unwrap();
            });
            check().unwrap();
        });
        assert_eq!(work.count(WorkKind::EngineSteps), (1 << 23) + 1);
        assert_eq!(work.count(WorkKind::SqlPlanSteps), (1 << 27) + 1);
        assert_eq!(STEPS.get(), None);
    }

    #[test]
    fn search_timeout_is_local_and_never_masks_cancellation() {
        with_search_deadline(Instant::now(), || {
            with_search_deadline(Instant::now() + std::time::Duration::from_secs(60), || {
                assert!(matches!(planning_charge(1), Err(crate::CoreError::Limit(m)) if m == SEARCH_TIMEOUT));
                scoped_flag_cancelled();
            });
        });
        check().unwrap();
    }

    fn scoped_flag_cancelled() {
        let flag = Arc::new(AtomicBool::new(true));
        install(flag.clone());
        assert!(matches!(check(), Err(crate::CoreError::Limit(m)) if m == CANCELLED));
        flag.store(false, Ordering::Release);
    }
}
