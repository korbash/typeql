//! Retain only complete, printable plans of published models. Logical
//! selection and display resolution have already run in this reader. The
//! projection key records their answers, not the file that asked for them.
//! Each dialect has its own planning rules and printer. The logical roots
//! remain shared across profiles.
//! Parameter declarations (including descriptions) are formula inputs.
//! No entry or node identity is persisted or shared between model owners.
use super::{CompiledQuery, DisplayFormulas, QueryContext, Result, Store, View};
use crate::interrupt::{count_work, planning_charge, WorkKind};
use crate::statistics::{ObservedInputs, QueryStatistics};
use crate::semantic_plan::TypeId;
use crate::sql::{relation, MaterializationChoice, Parameter, ResultColumn};
use crate::storage::{CellId, GraphCell, LocalCells, Manifest};
use std::collections::{BTreeMap, VecDeque};
use std::mem::size_of;
use std::sync::{Arc, Mutex};

#[derive(PartialEq, Eq)]
#[cfg_attr(test, derive(Clone))]
struct Projection {
    root: CellId,
    dialect: relation::Dialect,
    columns: Vec<(String, Option<CellId>)>,
    row: Option<(CellId, bool)>,
    display: Vec<(TypeId, CellId, bool)>,
    choice: (Option<usize>, bool),
    max_lag: Option<u64>,
    cost_search: bool,
}

impl Projection {
    fn new(view: &View<'_>, formulas: &DisplayFormulas, query: QueryContext<'_>) -> Self {
        let mut display = formulas
            .bindings()
            .map(|(dtype, f)| (dtype.identity(), f.cell, f.explicit))
            .collect::<Vec<_>>();
        display.sort_unstable();
        Self {
            root: *view.root,
            dialect: query.dialect,
            columns: view.columns.to_vec(),
            row: formulas.row.as_ref().map(|f| (f.cell, f.explicit)),
            display,
            choice: (query.mode.forced, query.mode.every),
            max_lag: query.max_lag,
            cost_search: query.statistics.is_some(),
        }
    }
}

pub(super) struct Plan {
    pub(super) relation: relation::Plan,
    pub(super) parameters: Vec<Parameter>,
    pub(super) result_columns: Vec<ResultColumn>,
    pub(super) materializations: Vec<MaterializationChoice>,
    pub search: Option<crate::statistics::search::SearchReport>,
}

impl Plan {
    fn print(&self) -> Result<CompiledQuery> {
        let (sql, reads) = self.relation.print_with_reads()?;
        Ok(CompiledQuery {
            dialect: self.relation.dialect().as_str().into(),
            sql,
            reads,
            parameters: self.parameters.clone(),
            result_columns: self.result_columns.clone(),
            materializations: self.materializations.clone(),
            search: self.search.clone(),
        })
    }
}

struct Entry {
    projection: Projection,
    manifest: Manifest,
    observations: ObservedInputs,
    sdk: TypeId,
    roots: Box<[CellId]>,
    plan: Plan,
    weight: usize,
}

// Plans larger than the pool still compile without evicting any entry.
const MAX_WEIGHT: usize = 64 << 20;
const MAX_ENTRIES: usize = 64;

/// The same plan pool owns its logical inputs. A root has exactly as many
/// owners as entries that name it. No model snapshot, name resolution or
/// synthesized SQL predicate is reachable from this index.
struct Root {
    cell: Arc<GraphCell>,
    owners: usize,
}

#[derive(Default)]
struct Pool {
    entries: VecDeque<Arc<Entry>>,
    roots: BTreeMap<(TypeId, CellId), Root>,
}

#[derive(Default)]
pub(crate) struct PlanCache(Mutex<Pool>);

impl PlanCache {
    /// Retain only the resolved application and display receivers in the
    /// projection key. Ordinary evaluation never consults this pool.
    pub(crate) fn projection_cell(
        &self,
        store: &Store,
        evaluator: &mut crate::semantic_plan::evaluation::Evaluator,
        local: &mut LocalCells,
        formula: crate::storage::CellFormula,
    ) -> std::result::Result<(CellId, Arc<GraphCell>), crate::CoreError> {
        store.temporary_with(evaluator, local, formula, |id| {
            self.root(store.sdk_types().identity(), id)
        })
    }

    pub(crate) fn root(&self, sdk: TypeId, id: CellId) -> Option<Arc<GraphCell>> {
        self.0
            .lock()
            .unwrap()
            .roots
            .get(&(sdk, id))
            .map(|root| root.cell.clone())
    }

    fn lookup(
        &self,
        query: QueryContext<'_>,
        projection: &Projection,
    ) -> Result<Option<Arc<Entry>>> {
        let _phase = crate::interrupt::Phase::PlanLookup.enter();
        let candidate = {
            let entries = &mut self.0.lock().unwrap().entries;
            let Some(index) = entries
                .iter()
                .position(|entry| &entry.projection == projection)
            else {
                return Ok(None);
            };
            let entry = entries.remove(index).unwrap();
            entries.push_front(entry.clone());
            entry
        };
        // Validation and printing never run under the owner's lock.
        let options = query.statistics.map(|stats| stats.options);
        if let Some(options) = options {
            let Some(report) = &candidate.plan.search else {
                return Ok(None);
            };
            // Only a larger effective allowance can reopen an unfinished search.
            if report.best_found()
                && super::search::effective_budget_ms(options.budget_ms) > report.budget_ms
            {
                return Ok(None);
            }
        }
        if !candidate.observations.valid(options)? {
            return Ok(None);
        }
        Ok(candidate.manifest.valid(query.store)?.then_some(candidate))
    }

    fn insert(
        &self,
        projection: Projection,
        manifest: Manifest,
        observations: ObservedInputs,
        plan: Plan,
        sdk: TypeId,
        roots: Box<[CellId]>,
        cells: &LocalCells,
    ) -> Result<()> {
        // Charge shared roots to each plan independently. Eviction order
        // then cannot leave a surviving plan with unaccounted inputs.
        let mut weight = plan.weight(&projection)
            .saturating_add(manifest.weight())
            .saturating_add(observations.weight());
        for id in &roots {
            planning_charge(0)?;
            weight = weight.saturating_add(root_weight(&cells[id]));
            if weight > MAX_WEIGHT {
                break;
            }
        }
        planning_charge(0)?;
        crate::interrupt::count_work_units(WorkKind::SqlPlanBytes, weight as u64);
        if weight > MAX_WEIGHT {
            return Ok(());
        }
        let mut evicted = Vec::new();
        let mut retired = Vec::new();
        let mut pool = self.0.lock().unwrap();
        let entries = &mut pool.entries;
        if let Some(index) = entries
            .iter()
            .position(|entry| entry.projection == projection)
        {
            evicted.push(entries.remove(index).unwrap());
        }
        let mut total = weight + entries.iter().map(|entry| entry.weight).sum::<usize>();
        while entries.len() >= MAX_ENTRIES || total > MAX_WEIGHT {
            let old = entries.pop_back().unwrap();
            total -= old.weight;
            evicted.push(old);
        }
        for &id in &roots {
            pool.roots
                .entry((sdk, id))
                .or_insert_with(|| Root {
                    cell: cells[&id].clone(),
                    owners: 0,
                })
                .owners += 1;
        }
        for old in &evicted {
            for &id in &old.roots {
                let key = (old.sdk, id);
                let root = pool.roots.get_mut(&key).expect("live plan owns its inputs");
                root.owners -= 1;
                if root.owners == 0 {
                    retired.push(pool.roots.remove(&key));
                }
            }
        }
        pool.entries.push_front(Arc::new(Entry {
            projection,
            manifest,
            observations,
            sdk,
            roots,
            plan,
            weight,
        }));
        drop(pool);
        count_work(WorkKind::SqlPlanStores);
        Ok(())
    }
}

/// Estimated resident cost, including the entry's ID, B-tree key and
/// owning Arc, cell slots, direct inputs and variable-sized formula/result.
/// Charge shared types by their already computed tree sizes. Admission
/// must never unfold or serialize a type DAG.
fn root_weight(cell: &GraphCell) -> usize {
    use crate::semantic_plan::{values::Value, Expr, Type};
    let fixed = size_of::<CellId>()
        + 2 * size_of::<((TypeId, CellId), Root)>()
        + 2 * size_of::<usize>()
        + size_of::<GraphCell>()
        + cell.formula.inputs.capacity() * size_of::<crate::storage::CellInput>()
        + cell.result.type_hash.capacity();
    // A guarded application may allocate two single-branch cases, each
    // with its check, default null and branch. Direct Apply is inline.
    let guards = match &cell.result.value {
        Value::Metric(plan) => match &plan.expression {
            Expr::Node(node) => {
                2 * (3 * size_of_val(node.as_ref()) + size_of::<crate::formula::Branch<Expr>>())
            }
            _ => 0,
        },
        _ => 0,
    };
    (fixed + guards).saturating_add(
        cell.result
            .r#type
            .tree_size()
            .saturating_mul(size_of::<Type>()),
    )
}

pub(super) fn compile(
    request: QueryContext<'_>,
    plans: &PlanCache,
    view: &View<'_>,
    formulas: std::result::Result<DisplayFormulas, crate::CoreError>,
    mut temporary: LocalCells,
) -> Result<CompiledQuery> {
    let store = request.store;
    planning_charge(0)?;
    // Resolution failures must follow the ordinary planner's diagnostic
    // ordering. Never consult a previous plan on an incomplete request.
    let key = match &formulas {
        Ok(formulas) if request.release.is_none() && store.can_reuse_plan() => {
            Some(Projection::new(view, formulas, request))
        }
        _ => None,
    };
    if let Some(key) = &key {
        let lookup = || plans.lookup(request, key);
        let entry = match request.statistics {
            Some(_) if key.choice == (None, false) => {
                match crate::interrupt::with_search_deadline(request.deadline, lookup) {
                    Err(super::Failure::Error(crate::CoreError::Limit(s)))
                        if s == crate::interrupt::SEARCH_TIMEOUT =>
                    {
                        return Err(crate::CoreError::Invalid(
                            "search_incomplete: timeout validating previous plan".into(),
                        )
                        .into());
                    }
                    result => result?,
                }
            }
            _ => lookup()?,
        };
        if let Some(entry) = entry {
            let query = entry.plan.print()?;
            count_work(WorkKind::SqlPlanHits);
            return Ok(query);
        }
    }
    // Snapshot IDs only, before the planner synthesizes local conditions.
    // The incoming overlay contains only resolved applications and structural
    // receivers that this request actually needed for the default display.
    let roots = key
        .as_ref()
        .map(|_| temporary.keys().copied().collect::<Box<[_]>>());
    let build = || {
        relation::with_interning(|| {
            super::compile_view(request, view, formulas, &mut temporary)
        })
    };
    let (plan, manifest) = if key.is_some() {
        Manifest::capture(store, build)?
    } else {
        (build()?, None)
    };
    // Only the live DAG survived the interner. Even its initial print must
    // succeed before admitting anything to the pool.
    let query = plan.print()?;
    if let (Some(key), Some(manifest), Some(roots)) = (key, manifest, roots) {
        plans.insert(
            key,
            manifest,
            request
                .statistics
                .map(QueryStatistics::take_inputs)
                .unwrap_or_default(),
            plan,
            store.sdk_types().identity(),
            roots,
            &temporary,
        )?;
    }
    Ok(query)
}

impl Plan {
    fn weight(&self, key: &Projection) -> usize {
        fn array<T>(v: &Vec<T>) -> usize {
            v.capacity() * size_of::<T>()
        }
        fn strings(v: &Vec<String>) -> usize {
            array(v) + v.iter().map(String::capacity).sum::<usize>()
        }
        let mut bytes =
            size_of::<Entry>() - size_of::<Manifest>() + array(&key.columns) + array(&key.display);
        bytes = bytes.saturating_add(self.search.as_ref().map_or(0, |report| report.weight()));
        for (name, _) in &key.columns {
            bytes += name.capacity();
        }
        bytes +=
            array(&self.parameters) + array(&self.result_columns) + array(&self.materializations);
        for p in &self.parameters {
            bytes += p.name.capacity()
                + p.binding.capacity()
                + p.parameter.capacity()
                + p.value_type.as_ref().map_or(0, String::capacity)
                + p.description.as_ref().map_or(0, String::capacity);
        }
        for c in &self.result_columns {
            bytes += c.name.capacity();
        }
        for m in &self.materializations {
            bytes += m.set.capacity()
                + m.enumerator.capacity()
                + strings(&m.demand)
                + strings(&m.tables)
                + array(&m.rejected)
                + array(&m.stages);
            for (name, table) in &m.sources {
                bytes += 4 * size_of::<String>() + name.capacity() + table.capacity();
            }
            for rejection in &m.rejected {
                bytes += strings(&rejection.tables) + rejection.reason.capacity();
            }
            for stage in &m.stages {
                bytes += strings(&stage.measures) + stage.source.capacity();
            }
        }
        bytes.saturating_add(self.relation.weight())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interrupt::{cancel_after, WorkCounters};
    use crate::semantic_plan::identity::{BaseIdentity, BuiltinKind};
    use crate::storage::{
        cell_operation::{Datum, Operation, SetRecipe},
        CellFormula,
    };

    fn model() -> (crate::PublishedModel, CellId, CellId) {
        let (engine, root, metric, _) = fixture();
        (engine.published().unwrap(), root, metric)
    }

    fn fixture() -> (crate::Engine, CellId, CellId, CellId) {
        let engine = crate::Engine::memory().unwrap();
        let store = &engine.0.store;
        let (root, metric, other) = engine.with(|| {
            let save = |operation, inputs: &[CellId]| {
                let formula = CellFormula {
                    operation,
                    inputs: inputs
                        .iter()
                        .copied()
                        .map(crate::storage::CellInput::Cell)
                        .collect(),
                };
                let value = crate::semantic_plan::evaluation::Evaluator::new(&store.sdk_types())
                    .unwrap()
                    .evaluate(&formula, store.fetch())
                    .unwrap();
                store.save_cell(formula, value).unwrap()
            };
            let builtin = |kind| {
                save(
                    Operation::Set(SetRecipe::Base(BaseIdentity::Builtin(kind))),
                    &[],
                )
            };
            let root = builtin(BuiltinKind::Unit);
            let metric = |n| {
                let literal = save(
                    Operation::Literal(Datum::Integer(n)),
                    &[builtin(BuiltinKind::Number)],
                );
                save(Operation::LiftLiteral, &[root, literal])
            };
            (root, metric(42), metric(43))
        });
        store.commit().unwrap();
        (engine, root, metric, other)
    }

    fn query(
        model: &crate::PublishedModel,
        root: CellId,
        metric: CellId,
        name: &str,
    ) -> CompiledQuery {
        model
            .with_reader(|store| {
                super::super::compile_metrics_for(
                    store,
                    &model.plans,
                    None,
                    None,
                    &root,
                    vec![(name.into(), metric)],
                )
            })
            .unwrap()
    }

    #[test]
    fn cancelled_snapshot_compilation_leaves_no_plan_or_session() {
        let (model, root, metric) = model();
        crate::context::without_session(|| {
            let compile = || {
                model.with_reader(|store| {
                    super::super::compile_metrics_for(
                        store,
                        &model.plans,
                        None,
                        None,
                        &root,
                        vec![("value".into(), metric)],
                    )
                })
            };
            assert!(matches!(
                crate::interrupt::cancel_after(0, compile),
                Err(crate::CoreError::Limit(message)) if message == crate::interrupt::CANCELLED
            ));
            assert!(model.plans.0.lock().unwrap().entries.is_empty());
            let first = compile().unwrap();
            assert_eq!(compile().unwrap().sql, first.sql);
        });
    }

    #[test]
    fn more_time_reopens_only_unfinished_searches() {
        use crate::statistics::{
            search::{SearchStatus, StopReason},
            PlanningOptions,
        };
        let (model, root, metric) = model();
        let limit = super::super::search::MAX_BUDGET_MS;
        let ordinary = query(&model, root, metric, "value");
        assert!(ordinary.search.is_none());
        let compile = |budget_ms, hit| {
            let options = PlanningOptions {
                budget_ms,
                ..Default::default()
            };
            let counters = WorkCounters::default();
            let _guard = counters.enter();
            let result = model
                .with_reader(|store| {
                    super::super::compile_metrics_for(
                        store,
                        &model.plans,
                        None,
                        Some(&options),
                        &root,
                        vec![("value".into(), metric)],
                    )
                })
                .unwrap();
            assert_eq!(counters.count(WorkKind::SqlPlanHits), u64::from(hit));
            assert_eq!(result.sql, ordinary.sql);
            result.search.unwrap()
        };
        // Exercise the real cache without depending on wall-clock exhaustion.
        let interrupted = || {
            let mut pool = model.plans.0.lock().unwrap();
            let entry = Arc::get_mut(pool.entries.front_mut().unwrap()).unwrap();
            let report = entry.plan.search.as_mut().unwrap();
            report.status = SearchStatus::BestFound;
            report.stop_reason = StopReason::Time;
        };
        assert_eq!(compile(limit / 2, false).status, SearchStatus::Optimal);
        assert_eq!(compile(limit, true).budget_ms, limit / 2);
        interrupted();
        assert!(compile(limit / 2, true).best_found());
        assert!(compile(limit / 4, true).best_found());
        assert_eq!(compile(limit, false).status, SearchStatus::Optimal);
        interrupted();
        assert!(compile(u64::MAX, true).best_found());
        assert!(query(&model, root, metric, "value").search.is_none());
    }

    #[test]
    fn reuse_checks_missing_and_losing_observations_on_the_same_publication() {
        use crate::statistics::{ObservationKey, PlanningOptions, StatisticsSnapshot};
        let key = |name: &str| ObservationKey::Logical {
            population: name.to_owned(),
        };
        let options = |values: &[(&str, u64)]| PlanningOptions {
            snapshot: StatisticsSnapshot::fixture(
                values.iter().map(|(name, n)| (key(name), *n)),
            ),
            budget_ms: 100,
        };
        let snapshot = options(&[("winner", 5), ("loser", 10)]);
        let original = QueryStatistics::new(&snapshot);
        assert_eq!(original.read(&key("winner")).unwrap().value, 5);
        assert_eq!(original.read(&key("loser")).unwrap().value, 10);
        assert!(original.read(&key("missing")).is_none());
        let (model, root, metric) = model();
        model
            .with_reader(|store| {
                super::super::compile_metrics_for(
                    store,
                    &model.plans,
                    None,
                    Some(&snapshot),
                    &root,
                    vec![("value".into(), metric)],
                )
            })
            .unwrap();
        // Exercise the real cache's fast path for the same publication.
        // This scalar fixture has no scans, so supply a search's exact inputs.
        let projection = {
            let mut pool = model.plans.0.lock().unwrap();
            let entry = Arc::get_mut(pool.entries.front_mut().unwrap()).unwrap();
            entry.observations = original.take_inputs();
            entry.projection.clone()
        };
        let store = model.reader().unwrap();
        let valid = |values: &[(&str, u64)]| {
            let next = options(values);
            let observations = QueryStatistics::new(&next);
            let query = QueryContext::projection(&store, None, Some(&observations));
            model
                .plans
                .lookup(query, &projection)
                .map_err(super::super::Failure::into_error)
                .unwrap()
                .is_some()
        };
        assert!(valid(&[("winner", 5), ("loser", 10), ("other", 2)]));
        assert!(!valid(&[("winner", 5), ("loser", 1)]));
        assert!(!valid(&[("winner", 5), ("loser", 10), ("missing", 0)]));
        assert!(!valid(&[("loser", 10)]));
    }

    #[test]
    fn switching_profiles_rebuilds_only_the_physical_plan() {
        use relation::Dialect::{Snowflake, Sqlite};
        let (model, root, metric) = model();
        let counters = WorkCounters::default();
        let _guard = counters.enter();
        model
            .with_reader(|store| {
                for dialect in [Snowflake, Sqlite, Snowflake, Sqlite] {
                    let mut temporary = LocalCells::new();
                    let (id, _) = model.plans.projection_cell(
                        store,
                        &mut crate::semantic_plan::evaluation::Evaluator::new(&store.sdk_types())?,
                        &mut temporary,
                        CellFormula::application(root, metric),
                    )?;
                    let view = View {
                        root: &root,
                        columns: &[("value".to_owned(), Some(id))],
                        places: &[None],
                        population_place: None,
                        diagnostic_path: None,
                    };
                    let request = QueryContext {
                        dialect,
                        ..QueryContext::projection(store, None, None)
                    };
                    let result = compile(
                        request,
                        &model.plans,
                        &view,
                        Ok(Default::default()),
                        temporary,
                    )
                    .map_err(super::super::Failure::into_error)?;
                    assert_eq!(result.dialect, dialect.as_str());
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(counters.count(WorkKind::SqlPlanStores), 2);
        assert_eq!(counters.count(WorkKind::SqlPlanHits), 2);
        assert_eq!(counters.count(WorkKind::TemporaryEvaluations), 1);
        assert_eq!(model.plans.0.lock().unwrap().roots.len(), 1);
    }

    #[test]
    fn plan_reuse_distinguishes_unlimited_zero_and_positive_lag() {
        let (model, root, metric) = model();
        let counters = WorkCounters::default();
        let _guard = counters.enter();
        model
            .with_reader(|store| {
                for limit in [None, Some(0), Some(60), None, Some(60)] {
                    super::super::compile_metrics_for(
                        store,
                        &model.plans,
                        limit,
                        None,
                        &root,
                        vec![("value".into(), metric)],
                    )?;
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(counters.count(WorkKind::SqlPlanStores), 3);
        assert_eq!(counters.count(WorkKind::SqlPlanHits), 2);
    }

    #[test]
    fn qualified_views_resolve_again_while_reusing_the_exact_application() {
        use crate::read_model::{
            DisplayRequest, DisplayTarget, ExplorerOutput, ExplorerRequest, SavedDisplayScope,
        };
        use crate::storage::{CellName, CellNameKey, DeclarationLocation, NameMetadata};
        let (engine, root, metric, other) = fixture();
        let store = &engine.0.store;
        store.begin().unwrap();
        let bind = |key, cell, line| {
            store
                .cell_put_name(
                    &key,
                    &CellName {
                        source: None,
                        cell,
                        metadata: NameMetadata::fixture(
                            "fixture",
                            Some(DeclarationLocation {
                                path: "data.lua".into(),
                                line,
                            }),
                            None,
                        ),
                    },
                )
                .unwrap()
        };
        bind(CellNameKey::object("data", "Totals"), root, 1);
        bind(CellNameKey::metric("left", "amount", root), metric, 2);
        bind(CellNameKey::metric("right", "value", root), metric, 3);
        bind(CellNameKey::metric("alternate", "value", root), other, 4);
        store.commit().unwrap();
        let model = engine.published().unwrap();
        let display = |namespace: &str| {
            let request = DisplayRequest {
                max_lag: None,
                selector: DisplayTarget::Name {
                    saved: typeql_protocol::protocol::SavedAddress {
                        cell: root.to_string(),
                        namespace: "data".into(),
                        name: "Totals".into(),
                        domain: None,
                    },
                },
                scope: Some(SavedDisplayScope {
                    path: Some("report.lua".into()),
                    namespace: Some(namespace.into()),
                    views: Some(vec![crate::scope::View {
                        rename: [("amount".into(), "value".into())].into(),
                        ..Default::default()
                    }]),
                }),
            };
            let ExplorerOutput::Compiled(output) =
                model.explorer(ExplorerRequest::Compile(request)).unwrap()
            else {
                panic!("expected projection")
            };
            output
        };
        let first = display("left");
        let counters = WorkCounters::default();
        let _guard = counters.enter();
        let same = display("right");
        assert_eq!(first.query.sql, same.query.sql);
        assert_eq!(counters.count(WorkKind::TemporaryEvaluations), 0);
        assert_eq!(counters.count(WorkKind::TemporaryRetainedHits), 1);
        assert_eq!(counters.count(WorkKind::SqlPlanHits), 1);
        assert_eq!(first.inspection.columns[0].binding.exported_name, "amount");
        let binding = &same.inspection.columns[0].binding;
        assert_eq!(binding.namespace, "right");
        assert_eq!(binding.definition.as_ref().unwrap().line, 3);
        let changed = display("alternate");
        assert_ne!(same.query.sql, changed.query.sql);
        assert_eq!(counters.count(WorkKind::TemporaryEvaluations), 1);
        assert_eq!(counters.count(WorkKind::SqlPlanHits), 1);
    }

    #[test]
    fn overlapping_plans_release_each_root_at_the_last_eviction() {
        let (engine, root, metric, other) = fixture();
        let model = engine.published().unwrap();
        let id = CellFormula::application(root, metric).id().unwrap();
        let sdk = engine.0.store.sdk_types().identity();
        let counters = WorkCounters::default();
        let _guard = counters.enter();
        query(&model, root, metric, "a");
        let mut changed = engine.0.store.sdk_types().clone();
        changed.insert(
            "Number".into(),
            crate::semantic_plan::Type::builtin(BuiltinKind::Bool),
        );
        assert!(model.plans.root(changed.identity(), id).is_none());
        assert_eq!(sdk, engine.0.store.sdk_types().identity());
        let first = Arc::downgrade(&model.plans.root(sdk, id).unwrap());
        query(&model, root, metric, "b");
        assert_eq!(counters.count(WorkKind::TemporaryEvaluations), 1);
        assert_eq!(counters.count(WorkKind::TemporaryRetainedHits), 1);
        assert_eq!(model.plans.0.lock().unwrap().roots.len(), 1);
        for i in 0..MAX_ENTRIES - 1 {
            query(&model, root, other, &format!("c{i}"));
        }
        assert_eq!(model.plans.0.lock().unwrap().roots[&(sdk, id)].owners, 1);
        assert!(first.upgrade().is_some());
        query(&model, root, other, "last");
        assert!(first.upgrade().is_none());
        assert_eq!(model.plans.0.lock().unwrap().roots.len(), 1);
        assert_eq!(counters.count(WorkKind::TemporaryEvaluations), 2);
        query(&model, root, metric, "b");
        assert_eq!(counters.count(WorkKind::TemporaryEvaluations), 3);
        assert!(model.reader().unwrap().cell(&id).is_none());
    }

    #[test]
    fn oversized_plan_owns_no_roots_and_does_not_evict() {
        let (model, root, metric) = model();
        query(&model, root, metric, "saved");
        let reader = model.reader().unwrap();
        let mut temporary = LocalCells::new();
        let id = reader
            .temporary_cell(
                &mut crate::semantic_plan::evaluation::Evaluator::new(&reader.sdk_types()).unwrap(),
                &mut temporary,
                CellFormula::application(root, metric),
            )
            .unwrap()
            .0;
        let columns = [("large".to_owned(), Some(id))];
        let view = View {
            root: &root,
            columns: &columns,
            places: &[None],
            population_place: None,
            diagnostic_path: None,
        };
        let request = QueryContext::projection(&reader, None, None);
        let mut key = Projection::new(&view, &DisplayFormulas::default(), request);
        let (plan, manifest) = Manifest::capture(&reader, || {
            relation::with_interning(|| {
                super::super::compile_view(
                    request,
                    &view,
                    Ok(Default::default()),
                    &mut temporary,
                )
            })
        })
        .map_err(super::super::Failure::into_error)
        .unwrap();
        let sdk = reader.sdk_types().identity();
        let manifest = manifest.unwrap();
        // The plan alone fits. Accounting for its logical inputs puts it over.
        let base = plan.weight(&key) + manifest.weight();
        let cost = root_weight(&temporary[&id]);
        assert!(cost >= size_of::<GraphCell>());
        let bytes = MAX_WEIGHT - base + key.columns[0].0.capacity();
        key.columns[0].0 = String::with_capacity(bytes);
        assert_eq!(plan.weight(&key) + manifest.weight(), MAX_WEIGHT);
        model
            .plans
            .insert(
                key,
                manifest,
                ObservedInputs::default(),
                plan,
                sdk,
                Box::new([id]),
                &temporary,
            )
            .map_err(super::super::Failure::into_error)
            .unwrap();
        let pool = model.plans.0.lock().unwrap();
        assert_eq!(pool.entries.len(), 1);
        assert_eq!(pool.entries[0].projection.columns[0].0, "saved");
        assert_eq!(pool.roots[&(sdk, id)].owners, 1);
    }

    #[test]
    fn published_readers_share_only_the_finished_plan() {
        let (model, root, metric) = model();
        let snapshot = model.revision.weak_snapshot();
        let plans = model.plans.clone();
        let first = query(&model, root, metric, "x");
        let counters = WorkCounters::default().with_timings();
        let again = std::thread::spawn(move || {
            let _guard = counters.enter();
            let query = query(&model, root, metric, "x");
            assert_eq!(counters.count(WorkKind::SqlPlanHits), 1);
            assert_eq!(counters.count(WorkKind::TemporaryEvaluations), 0);
            assert_eq!(counters.count(WorkKind::TemporaryRetainedHits), 1);
            assert_eq!(counters.count(WorkKind::SqlTranslations), 0);
            assert_eq!(counters.count(WorkKind::SqlNodes), 0);
            assert_eq!(counters.count(WorkKind::SqlDemandNodes), 0);
            assert!(counters.count(WorkKind::SqlPrintedNodes) > 0);
            let timings = counters.take_timings();
            assert!(timings.contains_key("plan_lookup"));
            assert!(timings.contains_key("printing"));
            for skipped in [
                "demand",
                "choice",
                "translation",
                "stages",
                "lower_rows",
                "flatten",
                "relational",
            ] {
                assert_eq!(timings[skipped], 0, "{skipped}");
            }
            query
        })
        .join()
        .unwrap();
        assert_eq!(first.sql, again.sql);
        assert!(snapshot.upgrade().is_none());
        let entry = plans.0.lock().unwrap().entries.front().unwrap().clone();
        assert!(entry.weight > size_of::<Entry>());
        assert!(cancel_after(0, || entry.plan.print()).is_err());
        // An interrupted print must not count as a completed print.
        let partial = WorkCounters::default();
        let _guard = partial.enter();
        assert!(cancel_after(1, || entry.plan.print()).is_err());
        assert_eq!(partial.count(WorkKind::SqlPrintedNodes), 0);
        let cancelled = entry.clone();
        std::thread::spawn(move || {
            crate::interrupt::install(Arc::new(std::sync::atomic::AtomicBool::new(true)));
            assert!(matches!(
                cancelled.plan.print(),
                Err(super::super::Failure::Error(crate::CoreError::Limit(_)))
            ));
        })
        .join()
        .unwrap();
        assert_eq!(entry.plan.print().ok().unwrap().sql, first.sql);
    }

    #[test]
    fn least_recent_plan_leaves_the_pool() {
        let (model, root, metric) = model();
        for index in 0..MAX_ENTRIES {
            query(&model, root, metric, &format!("c{index}"));
        }
        let counters = WorkCounters::default();
        let _guard = counters.enter();
        query(&model, root, metric, "c0");
        query(&model, root, metric, "next");
        query(&model, root, metric, "c0");
        query(&model, root, metric, "c1");
        assert_eq!(model.plans.0.lock().unwrap().entries.len(), MAX_ENTRIES);
        assert_eq!(counters.count(WorkKind::SqlPlanHits), 2);
        assert_eq!(counters.count(WorkKind::SqlPlanStores), 2);
        assert!(counters.count(WorkKind::SqlPlanBytes) > 0);
    }

    #[test]
    fn changed_columns_and_choice_policy_cannot_hit_the_ordinary_plan() {
        let (model, root, metric) = model();
        let counters = WorkCounters::default();
        let _guard = counters.enter();
        let first = query(&model, root, metric, "x");
        let second = query(&model, root, metric, "y");
        assert_ne!(first.sql, second.sql);
        assert_eq!(second.result_columns[0].name, "y");
        assert_eq!(counters.count(WorkKind::SqlPlanHits), 0);
        assert_eq!(counters.count(WorkKind::SqlPlanStores), 2);
        for mode in [
            WorkCounters::forcing_choice(1),
            WorkCounters::listing_choices(),
        ] {
            let _other = mode.enter();
            query(&model, root, metric, "x");
            assert_eq!(mode.count(WorkKind::SqlPlanHits), 0);
            assert_eq!(mode.count(WorkKind::SqlPlanStores), 1);
        }
        assert_eq!(query(&model, root, metric, "x").sql, first.sql);
        assert_eq!(counters.count(WorkKind::SqlPlanHits), 1);
    }

    #[test]
    fn extra_names_for_one_metric_do_not_repeat_translation() {
        let (model, root, metric) = model();
        let store = model.reader().unwrap();
        let translations = |width| {
            let counters = WorkCounters::default();
            let _guard = counters.enter();
            let columns = (0..width).map(|i| (format!("v{i}"), metric)).collect();
            let query = super::super::compile_metrics(&store, &root, columns).unwrap();
            assert_eq!(query.result_columns.len(), width);
            assert_eq!(counters.count(WorkKind::SqlPlanHits), 0);
            counters.count(WorkKind::SqlTranslations)
        };
        let narrow = translations(8);
        assert!(narrow > 0);
        assert_eq!(translations(64), narrow);
    }
}
