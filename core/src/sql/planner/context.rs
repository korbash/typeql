//! The request borrows one immutable catalogue and statistics snapshot.
//! Only the trial's replay prefix crosses a physical branch boundary.
use super::{
    materializations::{Mode, Want},
    scope::StageInput,
    search::{self, Trial},
    Failure, QueryRecoveries, Store,
};
use crate::{storage::CellId, CoreError};
use std::{
    cell::RefCell,
    cmp::Ordering,
    collections::{BTreeSet, HashSet},
    time::Instant,
};

#[derive(Clone, Copy)]
pub(super) struct QueryContext<'a> {
    pub store: &'a Store,
    pub dialect: crate::sql::relation::Dialect,
    pub max_lag: Option<u64>,
    pub release: Option<&'a crate::refresh::ReadPin>,
    pub statistics: Option<&'a crate::statistics::QueryStatistics<'a>>,
    pub mode: Mode,
    pub started: Instant,
    pub budget_ms: u64,
    pub deadline: Instant,
}

impl<'a> QueryContext<'a> {
    pub fn new(store: &'a Store, started: Instant, budget_ms: u64, mode: Mode) -> Self {
        let budget_ms = search::effective_budget_ms(budget_ms);
        Self {
            store,
            dialect: crate::sql::relation::Dialect::Snowflake,
            max_lag: None,
            release: None,
            statistics: None,
            mode,
            started,
            budget_ms,
            deadline: search::deadline(started, budget_ms),
        }
    }
    pub fn projection(
        store: &'a Store,
        max_lag: Option<u64>,
        statistics: Option<&'a crate::statistics::QueryStatistics<'a>>,
    ) -> Self {
        let (forced, every) = crate::interrupt::choice_mode();
        let mode = Mode { forced, every };
        let budget = statistics
            .filter(|_| forced.is_none() && !every)
            .map_or(search::MAX_BUDGET_MS, |stats| stats.options.budget_ms);
        Self {
            max_lag,
            statistics,
            ..Self::new(store, Instant::now(), budget, mode)
        }
    }

    pub fn direct(store: &'a Store) -> Self {
        Self::new(
            store,
            Instant::now(),
            search::MAX_BUDGET_MS,
            Mode::default(),
        )
    }
}

pub(super) struct Attempt<'a> {
    pub request: QueryContext<'a>,
    /// Request-local exclusion, including dependencies of the refresh target.
    pub independent: Option<&'a super::refresh_reads::Independent>,
    pub recoveries: RefCell<QueryRecoveries>,
    trial: Option<RefCell<Trial>>,
}

impl<'a> Attempt<'a> {
    pub fn new(request: QueryContext<'a>, trial: Option<Trial>) -> Self {
        Self {
            request,
            independent: None,
            recoveries: Default::default(),
            trial: trial.map(RefCell::new),
        }
    }
    pub fn direct(store: &'a Store) -> Self {
        Self::new(QueryContext::direct(store), None)
    }
    pub fn store(&self) -> &'a Store {
        self.request.store
    }

    pub(super) fn scan(&self, name: &str, database: &str, table: &str) -> Result<String, CoreError> {
        match self.request.release {
            Some(pin) => pin.scan(name, database, table),
            None => Ok(crate::storage::bindings::constraints::scan(database, table)),
        }
    }
    pub fn into_trial(self) -> Trial {
        self.trial.unwrap().into_inner()
    }
    pub(super) fn rebuild(&self) {
        self.recoveries.borrow_mut().rebuild();
        if let Some(trial) = &self.trial {
            trial.borrow_mut().rebuild();
        }
    }

    /// A retry must come from this trial. Both the reader loop and an
    /// isolated search probe use this boundary, including the same deadline.
    pub(super) fn accept_pass<T>(&self, result: super::Result<T>) -> super::Result<Option<T>> {
        match result {
            Err(Failure::Error(CoreError::RetryPhysicalChoice {})) => {
                crate::interrupt::check()?;
                let Some(trial) = &self.trial else {
                    return super::defect("a physical retry outside its trial");
                };
                trial.borrow_mut().retry()?;
                self.recoveries.borrow_mut().rebuild();
                Ok(None)
            }
            result => result.map(Some),
        }
    }

    /// The branch keeps newly discovered readers across passes. Each
    /// translation starts from fresh demand and must confirm its choices.
    pub(super) fn with_readers<T>(
        &self,
        mut build: impl FnMut(&HashSet<StageInput>, &BTreeSet<CellId>) -> super::Result<T>,
    ) -> super::Result<T> {
        use crate::interrupt::{self, WorkKind};

        let mut whole = HashSet::new();
        let mut late = BTreeSet::new();
        loop {
            let miss = match self.accept_pass(build(&whole, &late)) {
                Ok(None) => continue,
                Ok(Some(value)) => return Ok(value),
                Err(Failure::LateMeasure(cell)) if late.insert(cell) => {
                    WorkKind::MaterializationMisses
                }
                Err(Failure::Uncovered(stage)) if whole.insert(stage.clone()) => {
                    WorkKind::ReaderConditionMisses
                }
                Err(error) => return Err(error),
            };
            interrupt::count_work(miss);
            interrupt::check()?;
            self.recoveries.borrow_mut().rebuild();
            if let Some(trial) = &self.trial {
                trial.borrow_mut().readers_grew();
            }
        }
    }

    pub fn misses(&self, count: u64) {
        if let Some(trial) = &self.trial {
            trial.borrow_mut().misses(count);
        }
    }
    pub fn excluded_lag(&self, tables: Vec<String>) {
        if let Some(trial) = &self.trial {
            let mut trial = trial.borrow_mut();
            for table in tables {
                trial.excluded_lag(&table);
            }
        }
    }
    pub fn compare_suppliers(&self) -> bool {
        self.trial.is_some()
    }
    pub fn include_enumeration(&self) -> bool {
        self.request.mode.every || self.compare_suppliers()
    }
    pub fn order_populations<T: Ord>(&self, keys: &mut [T]) {
        if self.compare_suppliers() {
            keys.sort_unstable();
        }
    }
    pub fn choose(&self, key: ChoiceKey, options: Alternatives) -> Result<usize, CoreError> {
        self.trial
            .as_ref()
            .expect("explicit physical choice")
            .borrow_mut()
            .choose(key, options)
    }
    pub fn choose_read(&self, key: ChoiceKey, indices: &[usize]) -> Result<usize, CoreError> {
        self.choose(key, Alternatives::Reads(indices.to_vec()))
    }
    pub fn compute_formula(&self, binding: &str, cell: CellId) -> Result<bool, CoreError> {
        Ok(self.choose(
            ChoiceKey::Formula(binding.into(), cell),
            Alternatives::Formula,
        )? == 1)
    }
    pub fn stage_stored(
        &self,
        population: &str,
        binding: &str,
        image: &str,
    ) -> Result<bool, CoreError> {
        Ok(!self.compare_suppliers()
            || self.choose(
                ChoiceKey::Stage(population.into()),
                Alternatives::Stage {
                    binding: binding.into(),
                    image: image.into(),
                },
            )? == 0)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ChoiceKey {
    Group(String),
    Enumerator(String),
    Supplier(String, Want),
    Recipe(String, Want, usize),
    Component(CellId),
    Formula(String, CellId),
    Stage(String),
    Population(String, String),
}

impl ChoiceKey {
    // Preserve the previous lexical family order independently of Rust
    // declaration order. A cell precedes a field within a supplier key.
    fn order(&self) -> (u8, &str, u8, Option<&CellId>, Option<&str>, usize) {
        match self {
            Self::Enumerator(binding) => (0, binding, 0, None, None, 0),
            Self::Formula(binding, key) => (1, binding, 0, Some(key), None, 0),
            Self::Group(population) => (2, population, 0, None, None, 0),
            Self::Population(binding, key) => (3, binding, 0, None, Some(key), 0),
            Self::Stage(population) => (4, population, 0, None, None, 0),
            Self::Supplier(binding, Want::Cell(cell)) => (5, binding, 0, Some(cell), None, 0),
            Self::Supplier(binding, Want::Field(field)) => (5, binding, 1, None, Some(field), 0),
            Self::Recipe(binding, Want::Cell(cell), read) => {
                (6, binding, 0, Some(cell), None, *read)
            }
            Self::Recipe(binding, Want::Field(field), read) => {
                (6, binding, 1, None, Some(field), *read)
            }
            Self::Component(cell) => (7, "", 0, Some(cell), None, 0),
        }
    }
    pub fn bytes(&self) -> usize {
        let (_, name, _, _, suffix, _) = self.order();
        size_of::<Self>() + name.len() + suffix.map_or(0, str::len)
    }
}
impl Ord for ChoiceKey {
    fn cmp(&self, other: &Self) -> Ordering {
        self.order().cmp(&other.order())
    }
}
impl PartialOrd for ChoiceKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Alternatives {
    // Binding names, in catalogue order. Logical computation follows them.
    Groups(Vec<String>, bool),
    // Exact read IDs in preference order, NOT offsets into a list of
    // suppliers. IDs are local to the binding in ChoiceKey. Its ordered
    // record is immutable under the request's snapshot and lag threshold.
    Reads(Vec<usize>),
    Recipes(Vec<CellId>),
    // Both binary decisions always try storage before computation.
    Formula,
    Stage { binding: String, image: String },
}
impl Alternatives {
    pub fn len(&self) -> usize {
        match self {
            Self::Groups(names, compute) => names.len() + usize::from(*compute),
            Self::Reads(ids) => ids.len(),
            Self::Recipes(ids) => ids.len(),
            Self::Formula | Self::Stage { .. } => 2,
        }
    }
    pub fn bytes(&self) -> usize {
        size_of::<Self>()
            + match self {
                Self::Groups(names, _) => {
                    names.capacity() * size_of::<String>()
                        + names.iter().map(String::capacity).sum::<usize>()
                }
                Self::Reads(ids) => ids.capacity() * size_of::<usize>(),
                Self::Recipes(ids) => ids.capacity() * size_of::<CellId>(),
                Self::Formula => 0,
                Self::Stage { binding, image } => binding.capacity() + image.capacity(),
            }
    }
}
