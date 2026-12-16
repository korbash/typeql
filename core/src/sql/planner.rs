//! The planner of SQL from cell plans and recovery records (architecture
//! §3.10, consolidation step 7). It translates the root population and the
//! displayed metrics of a query into `relation::Query` directly: a population
//! becomes rows, an expression becomes a typed scalar node on those rows.
//! Decisions about parts and branches come from the narrowing engine;
//! placement (joins of lookups, pushdown, shared subexpressions) is left to
//! the passes over the relational representation.
//!
//! Translating a cell is a function of the cell and the rows it is read on
//! (`values::cell`): the rows carry the part and the stage, and the result
//! never depends on the select being built, so each node of the formula DAG
//! is translated once per rows.
#[cfg(test)]
mod alternatives;
mod apply;
mod calls;
mod conditions;
mod context;
use context::{Attempt, QueryContext};
mod data_tests;
pub(super) use data_tests::{compile_test, row_scalars, Untrusted, Wrap};
mod display;
mod guard;
mod history;
mod lookups;
mod parts;
mod pipeline;
mod reads;
mod recoveries;
pub(crate) mod refresh_reads;
mod search;
pub(crate) use recoveries::QueryRecoveries;
mod reuse;
pub(crate) use reuse::PlanCache;
mod layout;
mod materializations;
mod rows;
mod scope;
mod stages;
mod stored;
mod values;

use super::relation::{From, Query, Select};
use super::{scalar::PhysicalType, CompiledQuery, ResultColumn, ResultColumnType, Sql};
use crate::dimension_display::DisplayFormulas;
use crate::interrupt::Phase;
use crate::lua_boundary::DeclarationLocation;
use crate::semantic_plan::values::Completed;
use crate::storage::{CellFormula, CellId, CellOverlay, LocalCells, ReadCells, Store};
use layout::Value;
use scope::{
    CteRows, LookupTarget, PopulationRows, ProductRole, RowChange, RowInput, Rows, RowsId, Scope,
    StageKey, TranslationKey,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

pub(crate) struct DisplayedPopulation {
    pub name: String,
    pub definition: String,
    pub location: String,
}
impl std::fmt::Display for DisplayedPopulation {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "{} ({})", self.name, self.location)
    }
}

/// Why the planner did not build a query: a form it does not translate (a
/// query error, listed in the transitional debts) or an error.
pub(super) enum Failure {
    Unsupported(String, Option<DeclarationLocation>),
    Defect(String, Option<DeclarationLocation>),
    NoStorage {
        message: String,
        population: String,
        definition: Option<String>,
    },
    /// A displayed value whose type has no common SQL scalar form
    /// (semantics §7.8); the display column names it.
    Undisplayable,
    /// A read of a restricted stage input the restriction does not cover.
    Uncovered(scope::StageInput),
    /// A reader absent from the demand of an otherwise stored group.
    LateMeasure(CellId),
    Error(crate::CoreError),
}

impl<E: Into<crate::CoreError>> std::convert::From<E> for Failure {
    fn from(error: E) -> Self {
        match error.into() {
            crate::CoreError::Internal(message) => Self::Defect(message, None),
            error => Self::Error(error),
        }
    }
}

pub(super) type Result<T> = std::result::Result<T, Failure>;

/// A model form rejected by checked returned-view preparation, using this
/// same compiler. An explicit request for another view gets the same error.
pub(super) fn unsupported<T>(what: impl Into<String>) -> Result<T> {
    Err(Failure::Unsupported(what.into(), None))
}

/// A form a checked model never gives the planner: a defect of the compiler.
pub(super) fn defect<T>(what: impl Into<String>) -> Result<T> {
    Err(Failure::Defect(what.into(), None))
}

impl Failure {
    fn into_error(self) -> crate::CoreError {
        match self {
            Self::Unsupported(form, location) => {
                crate::CoreError::Read(crate::ReadFailure::SqlLowering {
                    message: format!("SQL is not built for {form}"),
                    location,
                })
            }
            Self::Defect(form, location) => {
                crate::CoreError::Read(crate::ReadFailure::SqlPlannerDefect {
                    message: format!("SQL planner defect: {form}"),
                    location,
                })
            }
            Self::Undisplayable => crate::CoreError::from(display::DISPLAY_TYPE_ERROR),
            Self::Uncovered(stage) => {
                crate::CoreError::Read(crate::ReadFailure::SqlPlannerDefect {
                    message: format!(
                        "SQL planner defect: an uncovered read of the restricted stage {}",
                        stage.population()
                    ),
                    location: None,
                })
            }
            Self::LateMeasure(cell) => {
                crate::CoreError::Read(crate::ReadFailure::SqlPlannerDefect {
                    message: format!(
                        "SQL planner defect: missing measure {cell} after rebuilding its group"
                    ),
                    location: None,
                })
            }
            Self::NoStorage { message, .. } => message.into(),
            Self::Error(error) => error,
        }
    }
}

pub(crate) enum Planning<'a> {
    Cost(&'a crate::statistics::PlanningOptions),
    Release(&'a crate::refresh::ReadPin),
}

/// The SQL of a display request. A form the planner does not translate is
/// an error of the request.
pub(crate) fn compile(
    store: &Store,
    plans: &PlanCache,
    max_lag: Option<u64>,
    options: Option<Planning<'_>>,
    view: View<'_>,
    formulas: std::result::Result<DisplayFormulas, crate::CoreError>,
    temporary: LocalCells,
) -> std::result::Result<CompiledQuery, crate::CoreError> {
    let _planning = Phase::Planning.enter();
    // A display error follows ordinary M1–M3 diagnostic ordering. The
    // experimental search deadline must not mask that diagnosis.
    let statistics = match options {
        Some(Planning::Cost(options)) if formulas.is_ok() => Some(crate::statistics::QueryStatistics::new(options)),
        _ => None,
    };
    let mut query = QueryContext::projection(store, max_lag, statistics.as_ref());
    if let Some(Planning::Release(pin)) = options {
        query.dialect = pin.profile;
        query.release = Some(pin);
    }
    reuse::compile(query, plans, &view, formulas, temporary).map_err(Failure::into_error)
}

fn compile_view(
    request: QueryContext<'_>,
    view: &View<'_>,
    formulas: std::result::Result<DisplayFormulas, crate::CoreError>,
    temporary: &mut LocalCells,
) -> Result<reuse::Plan> {
    let (formulas, display_error) = match formulas {
        Ok(formulas) => (formulas, None),
        Err(error) => (DisplayFormulas::default(), Some(error)),
    };
    let mode = request.mode;
    if request.statistics.is_some() && mode.forced.is_none() && !mode.every {
        return search::plan(request, |attempt| {
            compile_attempt(attempt, view, &formulas, None, temporary, mode)
        });
    }
    QueryRecoveries::plan(request, |attempt, mode| {
        compile_attempt(
            attempt,
            view,
            &formulas,
            display_error.clone(),
            temporary,
            mode,
        )
    })
}

fn compile_attempt(
    attempt: &Attempt<'_>,
    view: &View<'_>,
    formulas: &DisplayFormulas,
    display_error: Option<crate::CoreError>,
    projection: &LocalCells,
    mode: materializations::Mode,
) -> Result<reuse::Plan> {
    with_decisions(
        attempt,
        view.root,
        view.columns,
        formulas,
        projection,
        mode,
        |temporary, reader_conditions, decisions| {
            plan(
                attempt,
                temporary,
                formulas,
                reader_conditions,
                decisions,
                view,
                display_error.clone(),
            )
        },
    )
}

/// A formula projection and a display share reader discovery, storage
/// selection and the retry boundary. Only their output contracts differ.
fn with_decisions<T>(
    attempt: &Attempt<'_>,
    root: &CellId,
    columns: &[(String, Option<CellId>)],
    formulas: &DisplayFormulas,
    projection: &LocalCells,
    mode: materializations::Mode,
    mut build: impl FnMut(
        &LocalCells,
        &HashMap<scope::StageInput, conditions::Restricted>,
        &materializations::Decisions,
    ) -> Result<T>,
) -> Result<T> {
    // A read that the restriction of its stage does not cover is never
    // served: the query is planned again with that stage whole. Each retry
    // makes one more stage whole or adds a previously unseen measure.
    attempt.with_readers(|whole, late| {
        // Share the projection's immutable cells. Synthetic reader conditions
        // belong to this attempt, including when a stage becomes whole.
        let temporary = &mut projection.clone();
        let demand_phase = Phase::Demand.enter();
        let mut evaluator = crate::semantic_plan::evaluation::Evaluator::new(&attempt.store().sdk_types())?;
        // The restricted source may have its own recovery. Removing that
        // filter changes which record must supply the stage's operands.
        // An unsupported optional proof can fall back to the full input. Keep
        // resource, cancellation and engine failures visible to the request.
        let (reader_conditions, demand) = match conditions::collect(
            attempt,
            temporary,
            &mut evaluator,
            root,
            columns,
            formulas,
            whole,
            late,
        ) {
            Ok(collected) => collected,
            Err(crate::CoreError::Invalid(_) | crate::CoreError::Semantic(_)) => {
                attempt.misses(1);
                crate::interrupt::count_work(crate::interrupt::WorkKind::MaterializationMisses);
                Default::default()
            }
            Err(error) => return Err(error.into()),
        };
        drop(demand_phase);
        let choice_phase = Phase::Choice.enter();
        let decisions =
            materializations::decide_all(attempt, &demand, mode, attempt.request.deadline)?;
        if mode.every {
            attempt.recoveries.borrow_mut().probe(&decisions);
        }
        drop(choice_phase);
        build(temporary, &reader_conditions, &decisions)
    })
}

/// The request a view is planned for.
pub(crate) struct View<'a> {
    pub root: &'a CellId,
    pub columns: &'a [(String, Option<CellId>)],
    pub places: &'a [Option<DeclarationLocation>],
    pub population_place: Option<&'a DisplayedPopulation>,
    pub diagnostic_path: Option<&'a str>,
}

fn planner<'a>(
    attempt: &'a Attempt<'a>,
    temporary: &'a BTreeMap<CellId, Arc<crate::storage::GraphCell>>,
    formulas: &'a DisplayFormulas,
    reader_conditions: &'a HashMap<scope::StageInput, conditions::Restricted>,
    decisions: &'a materializations::Decisions,
    diagnostic_path: Option<&str>,
) -> Result<Planner<'a>> {
    let store = attempt.store();
    Ok(Planner {
        attempt,
        store,
        display_formulas: formulas,
        diagnostic_path: diagnostic_path.unwrap_or("").to_owned(),
        untrusted: None,
        fetch: CellOverlay {
            store,
            local: temporary,
        },
        reads: rows::Reads::default(),
        ctes: Vec::new(),
        cte_rows: HashMap::new(),
        names: 0,
        aliases: 0,
        evaluator: crate::semantic_plan::evaluation::Evaluator::new(&store.sdk_types())?,
        reader_conditions,
        population_facts: HashMap::new(),
        population_sources: HashMap::new(),
        restricted_inputs: 0,
        outer_conditions: Vec::new(),
        outer_facts: HashMap::new(),
        parameters: Vec::new(),
        shapes: HashMap::new(),
        field_roles: HashMap::new(),
        role_names: Vec::new(),
        role_ids: HashMap::new(),
        stages: Vec::new(),
        stage_indices: HashMap::new(),
        served_stages: HashMap::new(),
        pending_images: HashMap::new(),
        group_key_reads: HashMap::new(),
        measures: HashMap::new(),
        window_columns: HashMap::new(),
        display_windows: HashMap::new(),
        display_parts: None,
        rows: Vec::new(),
        populations: HashMap::new(),
        product_path: Vec::new(),
        parts: HashMap::new(),
        derived: HashMap::new(),
        found_rows: HashMap::new(),
        same_rows: HashMap::new(),
        lookup_targets: HashMap::new(),
        present_markers: HashMap::new(),
        row_inputs: HashMap::new(),
        role_inputs: HashSet::new(),
        metric_populations: HashMap::new(),
        metric_parts: Vec::new(),
        recovered: HashMap::new(),
        decisions,
        records: HashMap::new(),
        materialization_misses: 0,
        value_recipes: HashMap::new(),
        joined_reads: HashMap::new(),
        values: HashMap::new(),
        translation_keys: HashMap::new(),
        narrowed_inputs: HashMap::new(),
        branch_rows: HashMap::new(),
        direct_inputs: HashMap::new(),
        cell_types: HashMap::new(),
        types_on_rows: HashMap::new(),
        key_ranges: HashMap::new(),
        assumed_types: HashMap::new(),
        read_kinds: HashMap::new(),
        type_slots: HashMap::new(),
        logical_layouts: HashMap::new(),
        layouts: Vec::new(),
    })
}

/// One plan of a view with the given restrictions of stage inputs.
fn plan(
    attempt: &Attempt<'_>,
    temporary: &BTreeMap<CellId, Arc<crate::storage::GraphCell>>,
    formulas: &DisplayFormulas,
    reader_conditions: &HashMap<scope::StageInput, conditions::Restricted>,
    decisions: &materializations::Decisions,
    view: &View<'_>,
    display_error: Option<crate::CoreError>,
) -> Result<reuse::Plan> {
    let _phase = Phase::Translation.enter();
    let View {
        root,
        columns,
        places,
        population_place,
        diagnostic_path,
    } = *view;
    let mut planner = planner(
        attempt,
        temporary,
        formulas,
        reader_conditions,
        decisions,
        diagnostic_path,
    )?;
    let translated = planner
        .display(root, columns, places, population_place, display_error)
        .and_then(|(mut query, columns)| Ok((planner.finish(&mut query)?, query, columns)));
    // A missing demand can hide a viable branch even if translation fails.
    attempt.misses(planner.materialization_misses);
    let (ctes, query, result_columns) = translated?;
    crate::interrupt::count_work_units(
        crate::interrupt::WorkKind::RestrictedStageInputs,
        planner.restricted_inputs,
    );
    crate::interrupt::count_work_units(
        crate::interrupt::WorkKind::MaterializationMisses,
        planner.materialization_misses,
    );
    let roles = output_roles(&mut planner);
    Ok(reuse::Plan {
        relation: super::relation::normalize_for(
            &ctes,
            &query,
            &roles,
            &planner.layouts,
            attempt.request.dialect,
        )?,
        parameters: std::mem::take(&mut planner.parameters),
        result_columns,
        materializations: decisions.explained.clone(),
        search: None,
    })
}

fn output_roles(planner: &mut Planner<'_>) -> super::relation::Roles {
    use crate::{formula::ValueShape, model::FactDomain, semantic_plan::identity::BaseIdentity};
    let mut roles = super::relation::Roles::default();
    let mut entity_names = HashMap::<&str, usize>::new();
    for shape in planner.shapes.keys() {
        if let ValueShape::Domain(FactDomain::Nominal(BaseIdentity::Declared(key))) = shape {
            *entity_names.entry(&key.name).or_default() += 1;
        }
    }
    for (shape, id) in &planner.shapes {
        match shape {
            ValueShape::Roles(fields) => {
                roles.fields.insert(
                    *id,
                    fields.iter().map(|field| field.as_str().into()).collect(),
                );
            }
            ValueShape::Domain(FactDomain::Nominal(base)) => {
                let name = match base {
                    BaseIdentity::Builtin(kind) => kind.name().into(),
                    BaseIdentity::Declared(key) if entity_names[key.name.as_str()] > 1 => {
                        format!("{}.{}", key.namespace, key.name).into()
                    }
                    BaseIdentity::Declared(key) => key.name.as_str().into(),
                };
                roles.entities.insert(*id, name);
                roles.domains.insert(base.clone(), *id);
            }
        }
    }
    roles.names = std::mem::take(&mut planner.role_names);
    roles
}

/// The SQL of a dimension displayed with the given metrics applied to it.
#[cfg(test)]
pub(crate) fn compile_metrics(
    store: &Store,
    root: &CellId,
    metrics: Vec<(String, CellId)>,
) -> std::result::Result<CompiledQuery, crate::CoreError> {
    compile_metrics_for(store, &PlanCache::default(), None, None, root, metrics)
}

#[cfg(test)]
fn compile_metrics_for(
    store: &Store,
    plans: &PlanCache,
    max_lag: Option<u64>,
    options: Option<&crate::statistics::PlanningOptions>,
    root: &CellId,
    metrics: Vec<(String, CellId)>,
) -> std::result::Result<CompiledQuery, crate::CoreError> {
    crate::semantic_plan::Type::with_proof_memo(|| {
        let mut evaluator = crate::semantic_plan::evaluation::Evaluator::new(&store.sdk_types())?;
        let mut columns = Vec::new();
        let mut temporary = LocalCells::new();
        for (name, metric) in metrics {
            let formula = CellFormula::application(*root, metric);
            let (id, _) = plans.projection_cell(store, &mut evaluator, &mut temporary, formula)?;
            columns.push((name, Some(id)));
        }
        let places = vec![None; columns.len()];
        let formulas = DisplayFormulas::prepare(store, plans, root, &columns, None, &mut temporary);
        let view = View {
            root,
            columns: &columns,
            places: &places,
            population_place: None,
            diagnostic_path: None,
        };
        compile(store, plans, max_lag, options.map(Planning::Cost), view, formulas, temporary)
    })
}

pub(super) struct Planner<'a> {
    attempt: &'a Attempt<'a>,
    store: &'a Store,
    display_formulas: &'a DisplayFormulas,
    diagnostic_path: String,
    untrusted: Option<&'a data_tests::Untrusted>,
    fetch: CellOverlay<'a>,
    reads: rows::Reads,
    ctes: Vec<(String, Query)>,
    cte_rows: HashMap<CteRows, String>,
    /// Numbers the CTEs in creation order.
    names: usize,
    aliases: usize,
    /// The narrowing engine: decisions about parts and branches.
    evaluator: crate::semantic_plan::evaluation::Evaluator,
    /// Parameters in the order the request lists them.
    parameters: Vec<super::Parameter>,
    /// Interned role lists of products: equal shapes compare equal.
    shapes: HashMap<crate::formula::ValueShape, usize>,
    field_roles: HashMap<usize, Vec<String>>,
    role_names: Vec<Arc<str>>,
    role_ids: HashMap<String, usize>,
    /// Aggregation and window stages: one per grouped population, with its
    /// columns; their CTEs are built when the query is finished.
    stages: Vec<stages::Stage>,
    stage_indices: HashMap<StageKey, usize>,
    /// The stage read from the tables of a record, by the population key of
    /// the record's set (an image, or `Unit`): one per record.
    served_stages: HashMap<String, usize>,
    /// The filter predicate of each stage input restricted by its readers.
    reader_conditions: &'a HashMap<scope::StageInput, conditions::Restricted>,
    /// The premises of each enumerated population (by key), for the check
    /// of reads of restricted stages.
    population_facts: HashMap<String, Arc<crate::semantic_plan::evaluation::FilterAssumptions>>,
    population_sources: HashMap<String, rows::PremiseSource>,
    /// Stage inputs built with a reader restriction (a probe metric).
    restricted_inputs: u64,
    /// While a filter predicate is planned on the rows of a population (by
    /// key): the predicates of the filters over it.
    /// One shared chain per walk and the active prefix for this predicate.
    outer_conditions: Vec<(String, Arc<[CellId]>, usize)>,
    /// The premises of rows of a population under outer filters, once each.
    outer_facts:
        HashMap<(String, Vec<CellId>), Arc<crate::semantic_plan::evaluation::FilterAssumptions>>,
    pending_images: HashMap<String, usize>,
    /// Key reads supplied by the row operator, indexed by the expression
    /// node and row origin that produced them.
    group_key_reads: HashMap<(RowsId, super::relation::SqlId), usize>,
    measures: HashMap<CellId, (usize, usize)>,
    /// Window values already placed on their population by another reader.
    window_columns: HashMap<(RowsId, String), HashMap<Sql, stages::WindowColumn>>,
    display_windows: HashMap<Sql, stages::WindowColumn>,
    display_parts: Option<String>,
    /// Interned rows.
    rows: Vec<Rows>,
    populations: HashMap<PopulationRows, Vec<Scope>>,
    product_path: Vec<ProductRole>,
    /// Binding the logical fact and assumptions of one selected storage part.
    parts: HashMap<(RowsId, String, usize), RowsId>,
    derived: HashMap<(RowsId, std::sync::Arc<RowChange>), RowsId>,
    /// Rows reached through a lookup, by the rows of the target, the
    /// lookup and whether a fact may have no row.
    found_rows: HashMap<(RowsId, std::sync::Arc<super::relation::Lookup>, bool), RowsId>,
    /// A lookup target read on the current row of the same relation
    /// (target, current rows).
    same_rows: HashMap<(RowsId, RowsId), RowsId>,
    lookup_targets: HashMap<LookupTarget, RowsId>,
    /// The marker column of each target made by `present_rows`.
    present_markers: HashMap<RowsId, String>,
    row_inputs: HashMap<RowInput, String>,
    /// Row inputs read as the rows of a product role.
    role_inputs: HashSet<String>,
    /// The rows of each recovered population, interned by its key (their
    /// relation is read once per query).
    recovered: HashMap<String, RowsId>,
    /// The decision of each record the demand pass saw read, and the forced
    /// choice of a check run (`materializations`).
    decisions: &'a materializations::Decisions,
    /// Each record read by the query with its decision, by binding key.
    records: HashMap<String, Arc<materializations::Record>>,
    /// Properties read that the demand pass did not foresee.
    materialization_misses: u64,
    /// The recipes of each requested value of each record (`materializations`).
    value_recipes: HashMap<(String, materializations::Want), Arc<[(usize, CellId)]>>,
    /// The reads of a recovery record joined by identity on rows, by the
    /// rows and the binding of the read (`materializations::realization`).
    joined_reads: HashMap<RowsId, std::collections::BTreeSet<String>>,
    /// The rows of a lookup population keep a relation per part. Each
    /// relation supplies all the metrics read by that lookup path.
    metric_populations: HashMap<(String, Option<CellId>), Vec<usize>>,
    metric_parts: Vec<apply::MetricPart>,
    /// The translation of each cell on each rows.
    values: HashMap<TranslationKey, Value>,
    translation_keys: HashMap<(CellId, RowsId), TranslationKey>,
    narrowed_inputs: HashMap<(CellId, RowsId), Option<scope::NarrowedRead>>,
    branch_rows: HashMap<(RowsId, CellId, bool), RowsId>,
    direct_inputs: HashMap<CellId, std::sync::Arc<[CellId]>>,
    cell_types: HashMap<CellId, Option<crate::semantic_plan::Type>>,
    types_on_rows: HashMap<(CellId, RowsId), crate::semantic_plan::Type>,
    key_ranges: HashMap<(CellId, RowsId), crate::semantic_plan::Type>,
    assumed_types: HashMap<(CellId, *const scope::Part), Option<crate::semantic_plan::Type>>,
    read_kinds: HashMap<crate::semantic_plan::Type, Option<layout::ReadKind>>,
    /// None while this attempt is resolving the type's physical identity.
    type_slots: HashMap<crate::semantic_plan::Type, Option<usize>>,
    logical_layouts: HashMap<std::sync::Arc<super::relation::TypeLayout>, usize>,
    layouts: Vec<std::sync::Arc<super::relation::TypeLayout>>,
}

impl Planner<'_> {
    /// The types of `cells` on the facts of `part` (the narrowing engine).
    fn assuming(
        &mut self,
        cells: &[CellId],
        part: &std::sync::Arc<scope::Part>,
    ) -> Result<Vec<Option<crate::semantic_plan::Type>>> {
        // The assumption object is owned by interned rows for the lifetime
        // of the planner. Aliases and row stages retain the same object.
        let part_id = std::sync::Arc::as_ptr(part);
        let missing = cells
            .iter()
            .copied()
            .filter(|cell| !self.assumed_types.contains_key(&(*cell, part_id)))
            .collect::<Vec<_>>();
        let types = self
            .evaluator
            .types_assuming(&missing, &part.assumption(), &mut self.fetch)?;
        self.assumed_types.extend(
            missing
                .into_iter()
                .zip(types)
                .map(|(cell, value)| ((cell, part_id), value)),
        );
        Ok(cells
            .iter()
            .map(|cell| self.assumed_types[&(*cell, part_id)].clone())
            .collect())
    }

    fn fetch(&mut self) -> &mut dyn ReadCells {
        &mut self.fetch
    }

    /// The population key of `source` read in the context of `formula`.
    fn population_key(
        &mut self,
        source: &crate::semantic_plan::values::Source,
        formula: &CellFormula,
    ) -> Result<String> {
        Ok(crate::semantic_plan::values::population_key(
            source,
            formula,
            self.fetch(),
        )?)
    }

    fn cte_name(&mut self, hint: &str) -> String {
        self.names += 1;
        format!("__typeql_{}_{hint}", self.names)
    }

    /// A named query. Its lookups are placed after every reader of its
    /// input rows has been planned.
    fn cte(&mut self, query: &Query, hint: &str) -> Result<super::relation::RelationRef> {
        Ok(self.name_cte(query, hint))
    }

    /// An owner may register a relation once by its row operation and input.
    fn row_cte(
        &mut self,
        rows: CteRows,
        query: &Query,
        hint: &str,
    ) -> super::relation::RelationRef {
        if let Some(name) = self.cte_rows.get(&rows) {
            return super::relation::RelationRef::Cte(name.clone());
        }
        let name = self.cte_name(hint);
        self.record_cte(name.clone(), query.clone());
        self.cte_rows.insert(rows, name.clone());
        super::relation::RelationRef::Cte(name)
    }

    /// Relations whose definition already has an owner, such as a late
    /// lookup-key projection, need only a fresh name.
    fn name_cte(&mut self, query: &Query, hint: &str) -> super::relation::RelationRef {
        let name = self.cte_name(hint);
        self.record_cte(name.clone(), query.clone());
        super::relation::RelationRef::Cte(name)
    }

    fn record_cte(&mut self, name: String, query: Query) {
        self.ctes.push((name, query));
    }

    fn record_target(
        &mut self,
        key: LookupTarget,
        query: Query,
        mut rows: Rows,
        hint: &str,
    ) -> RowsId {
        let name = self.cte_name(hint);
        rows.lookup_filter |= matches!(key, LookupTarget::Filtered { .. });
        rows.relation = super::relation::RelationRef::Cte(name.clone());
        self.ctes.push((name, query));
        let id = self.add_rows(rows);
        self.lookup_targets.insert(key, id);
        id
    }

    /// Lists a parameter once; conflicting declarations of one name are an
    /// error.
    fn parameter(&mut self, parameter: super::Parameter) -> Result<()> {
        if let Some(known) = self
            .parameters
            .iter()
            .find(|known| known.name == parameter.name)
        {
            if known.value_type != parameter.value_type
                || known.description != parameter.description
                || known.role != parameter.role
            {
                return Err(crate::CoreError::from(format!(
                    "parameter {} has conflicting declarations",
                    parameter.name
                ))
                .into());
            }
            return Ok(());
        }
        self.parameters.push(parameter);
        Ok(())
    }

    /// The shape of a product with these roles.
    fn shape(&mut self, shape: crate::formula::ValueShape) -> super::relation::Shape {
        let next = self.shapes.len();
        match shape {
            crate::formula::ValueShape::Roles(fields)
                if fields
                    .iter()
                    .enumerate()
                    .all(|(index, role)| role == &(index + 1).to_string()) =>
            {
                super::relation::Shape::Product {
                    roles: None,
                    arity: fields.len(),
                }
            }
            crate::formula::ValueShape::Roles(fields) => {
                let arity = fields.len();
                let index = *self
                    .shapes
                    .entry(crate::formula::ValueShape::Roles(fields.clone()))
                    .or_insert(next);
                self.field_roles.entry(index).or_insert(fields);
                super::relation::Shape::Product {
                    roles: Some(index),
                    arity,
                }
            }
            shape => super::relation::Shape::Identity(*self.shapes.entry(shape).or_insert(next)),
        }
    }

    fn role_id(&mut self, role: &str) -> usize {
        if let Some(&known) = self.role_ids.get(role) {
            return known;
        }
        let index = self.role_names.len();
        self.role_names.push(Arc::from(role));
        self.role_ids.insert(role.to_owned(), index);
        index
    }

    fn alias(&mut self, prefix: &str) -> String {
        self.aliases += 1;
        format!("{prefix}{}", self.aliases)
    }

    /// Interns rows.
    fn add_rows(&mut self, mut rows: Rows) -> RowsId {
        rows.origin.get_or_insert(self.rows.len());
        self.rows.push(rows);
        self.rows.len() - 1
    }

    fn rows(&self, id: RowsId) -> &Rows {
        &self.rows[id]
    }

    fn derive(&mut self, id: RowsId, change: RowChange) -> RowsId {
        let change = std::sync::Arc::new(change);
        let key = (id, change.clone());
        if let Some(&known) = self.derived.get(&key) {
            #[cfg(test)]
            {
                let mut expected = self.rows(id).clone();
                change.apply(&mut expected);
                if let Some(base) = expected.branch_start {
                    expected.branch_start = Some(self.derived[&(base, change)]);
                }
                assert!(
                    expected == *self.rows(known),
                    "derived row context mismatch"
                );
            }
            return known;
        }
        let mut rows = self.rows(id).clone();
        change.apply(&mut rows);
        if let Some(base) = rows.branch_start {
            let base_key = (base, change.clone());
            let unbranched = match self.derived.get(&base_key) {
                Some(&known) => known,
                None => {
                    let mut unbranched = self.rows(base).clone();
                    change.apply(&mut unbranched);
                    debug_assert!(unbranched.branch_start.is_none());
                    let next = self.add_rows(unbranched);
                    self.derived.insert(base_key, next);
                    next
                }
            };
            rows.branch_start = Some(unbranched);
        }
        let derived = self.add_rows(rows);
        self.derived.insert(key, derived);
        derived
    }

    /// The rows `id` with the population `key` bound to them too.
    fn bind(&mut self, id: RowsId, key: &str, binding: scope::Binding) -> RowsId {
        if self.rows(id).binding(key) == Some(&binding) {
            return id;
        }
        self.derive(id, RowChange::Bind(key.to_owned(), binding))
    }

    /// The rows of all facts of the population `key` (no filter applies).
    fn whole(&mut self, id: RowsId, key: &str) -> RowsId {
        self.derive(id, RowChange::Whole(Some(key.to_owned())))
    }

    /// The rows of a select narrowed by a filter: no longer all facts of
    /// any population below it.
    fn filtered(&mut self, id: RowsId) -> RowsId {
        if self.rows(id).whole.is_none() {
            return id;
        }
        self.derive(id, RowChange::Whole(None))
    }

    /// Operands read before SQL can evaluate windows must read their
    /// window values from the preceding population stage.
    fn before_window(&mut self, id: RowsId) -> RowsId {
        if self.rows(id).before_window {
            return id;
        }
        self.derive(id, RowChange::BeforeWindow)
    }

    /// The rows `id` whose facts belong to `part`.
    fn in_part(&mut self, id: RowsId, part: std::sync::Arc<scope::Part>) -> RowsId {
        self.derive(id, RowChange::Part(Some(part)))
    }

    /// The rows `id` without an assumption about a part.
    fn without_part(&mut self, id: RowsId) -> RowsId {
        if self.rows(id).part.is_none() {
            return id;
        }
        self.derive(id, RowChange::Part(None))
    }

    /// The rows `id` on which the aggregates of the groups `key` are computed.
    fn in_stage(&mut self, id: RowsId, stage: usize) -> RowsId {
        self.derive(id, RowChange::Stage(stage))
    }

    /// The rows of the root population with one column per displayed metric:
    /// one select over its rows, or one per part joined by `UNION ALL`.
    fn display(
        &mut self,
        root: &CellId,
        columns: &[(String, Option<CellId>)],
        places: &[Option<DeclarationLocation>],
        population_place: Option<&DisplayedPopulation>,
        display_error: Option<crate::CoreError>,
    ) -> Result<(Query, Vec<ResultColumn>)> {
        // Population failures describe the displayed set before any column
        // is read. A column's location would misattribute their cause.
        let scopes =
            self.populations(root)
                .map_err(|failure| match (failure, population_place) {
                    (
                        Failure::NoStorage {
                            message,
                            population,
                            definition,
                        },
                        Some(place),
                    ) => Failure::NoStorage {
                        message: if definition.as_deref() == Some(place.definition.as_str()) {
                            message
                        } else if population == place.name {
                            format!("{message} returned at {}", place.location)
                        } else {
                            format!("{message} for displayed set {place}")
                        },
                        population,
                        definition,
                    },
                    (Failure::Unsupported(form, location), Some(place)) => {
                        Failure::Unsupported(format!("{form} for displayed set {place}"), location)
                    }
                    (Failure::Defect(form, location), Some(place)) => {
                        Failure::Defect(format!("{form} for displayed set {place}"), location)
                    }
                    (Failure::Error(crate::CoreError::Invalid(message)), Some(place)) => {
                        Failure::Error(format!("{message} for displayed set {place}").into())
                    }
                    (failure, _) => failure,
                })?;
        if let Some(error) = display_error {
            return Err(error.into());
        }
        // The request lists the parameters of the columns before those of
        // the population.
        let population_parameters = std::mem::take(&mut self.parameters);
        let mut parts = Vec::new();
        for scope in scopes {
            let mut projection = Vec::new();
            for ((name, column), place) in columns
                .iter()
                .zip(places.iter().chain(std::iter::repeat(&None)))
            {
                let context = place
                    .as_ref()
                    .and_then(|place| self.store.diagnostic_place(place));
                // A form the planner does not build names the column and
                // where it is declared.
                let shown = self
                    .shown(root, column, &scope)
                    .map_err(|failure| match failure {
                        Failure::Unsupported(ref form, _) | Failure::Defect(ref form, _) => {
                            let form = match &context {
                                Some(place) => format!("{form} in display column {name} ({place})"),
                                None => format!("{form} in display column {name}"),
                            };
                            match failure {
                                Failure::Unsupported(..) => {
                                    Failure::Unsupported(form, place.clone())
                                }
                                _ => Failure::Defect(form, place.clone()),
                            }
                        }
                        Failure::Undisplayable => Failure::Error(match &context {
                            Some(place) => crate::CoreError::from(format!(
                                "display column {name} requires a common SQL scalar type ({place})"
                            )),
                            None => display::type_error_of(name),
                        }),
                        Failure::NoStorage {
                            message,
                            population,
                            definition,
                        } => Failure::NoStorage {
                            message: match &context {
                                Some(place) => {
                                    format!("{message} in display column {name} ({place})")
                                }
                                None => format!("{message} in display column {name}"),
                            },
                            population,
                            definition,
                        },
                        Failure::Error(crate::CoreError::Invalid(message)) => {
                            Failure::Error(crate::CoreError::Invalid(match &context {
                                Some(place) => {
                                    format!("{message} in display column {name} ({place})")
                                }
                                None => format!("{message} in display column {name}"),
                            }))
                        }
                        failure => failure,
                    });
                projection.push(shown?);
            }
            parts.push((projection, scope));
        }
        // The columns of the parts meet in `UNION ALL` in one physical type;
        // a part where a column is always null takes that type. Parts that
        // show different kinds (a fact in one, Unit's "all" in another) show
        // text (semantics §7.8).
        let mut carriers = Vec::new();
        for index in 0..columns.len() {
            let kinds = parts
                .iter()
                .map(|(projection, _)| &projection[index])
                .filter(|value| !layout::always_null(value))
                .map(|value| value.physical())
                .collect::<HashSet<_>>();
            let physical = match kinds.len() {
                0 => parts
                    .iter()
                    .filter_map(|(projection, _)| {
                        let value = &projection[index];
                        (!value.is_untyped_null()).then(|| value.physical())
                    })
                    .reduce(PhysicalType::common)
                    .filter(|kind| *kind != PhysicalType::Variant)
                    .unwrap_or(PhysicalType::Text),
                1 => *kinds.iter().next().expect("one kind"),
                _ => {
                    let common = kinds
                        .iter()
                        .copied()
                        .reduce(super::scalar::PhysicalType::common)
                        .expect("kinds");
                    if common != super::scalar::PhysicalType::Variant {
                        // Integers among fixed point numbers are numbers.
                        for (projection, _) in &mut parts {
                            let value = projection[index].clone();
                            if !layout::always_null(&value) && value.physical() != common {
                                projection[index] =
                                    super::scalar::widen(&value, value.physical(), common)?;
                            }
                        }
                        common
                    } else {
                        for (projection, _) in &mut parts {
                            let value = projection[index].clone();
                            if !layout::always_null(&value)
                                && value.physical() != super::scalar::PhysicalType::Text
                            {
                                projection[index] = display::text_of(value)?;
                            }
                        }
                        super::scalar::PhysicalType::Text
                    }
                }
            };
            let nullable = parts
                .iter()
                .any(|(projection, _)| projection[index].nullable());
            carriers.push((physical, nullable));
        }
        let mut result_columns = columns
            .iter()
            .zip(&carriers)
            .map(|((name, _), &(physical, nullable))| ResultColumn {
                name: name.clone(),
                kind: match physical {
                    PhysicalType::Bool => ResultColumnType::Bool,
                    PhysicalType::Int => ResultColumnType::Integer,
                    PhysicalType::Decimal => ResultColumnType::Number,
                    PhysicalType::Double => ResultColumnType::Double,
                    PhysicalType::Text => ResultColumnType::String,
                    PhysicalType::Date => ResultColumnType::Day,
                    PhysicalType::Timestamp => ResultColumnType::DateTime,
                    PhysicalType::Time => ResultColumnType::Time,
                    PhysicalType::Variant => ResultColumnType::Variant,
                },
                nullable,
            })
            .collect::<Vec<_>>();
        if result_columns.is_empty() {
            result_columns.push(ResultColumn {
                name: "__row".into(),
                kind: ResultColumnType::Integer,
                nullable: false,
            });
        }
        let several = parts.len() > 1;
        let mut selects = Vec::new();
        for (projection, scope) in parts {
            let mut projection = projection
                .into_iter()
                .zip(&carriers)
                .zip(columns)
                .map(|((value, (physical, _)), (name, _))| {
                    let value = if several
                        && layout::always_null(&value)
                        && value.physical() != *physical
                    {
                        super::scalar::typed_null(*physical)
                    } else {
                        value
                    };
                    value.aliased(name)
                })
                .collect::<Vec<_>>();
            if projection.is_empty() {
                projection.push(Sql::int(1).aliased("__row"));
            }
            let current = self.rows(scope.rows);
            if let Some((origin, population)) = current.origin.zip(current.whole.clone()) {
                if let Some(windows) = self.window_columns.get(&(origin, population)) {
                    self.display_windows.extend(
                        windows
                            .iter()
                            .map(|(value, column)| (value.clone(), column.clone())),
                    );
                }
            }
            selects.push(self.select(projection, scope)?);
        }
        for parameter in population_parameters {
            self.parameter(parameter)?;
        }
        match selects.len() {
            1 => Ok((selects.pop().expect("one select"), result_columns)),
            _ => {
                let rows = self.cte(&Query::union(selects, true), "rows")?;
                if let super::relation::RelationRef::Cte(name) = &rows {
                    self.display_parts = Some(name.clone());
                }
                let alias = self.alias("q");
                let mut projection = columns
                    .iter()
                    .zip(carriers)
                    .map(|((name, _), (physical, nullable))| {
                        Sql::column(&alias, name, physical, nullable).aliased(name)
                    })
                    .collect::<Vec<_>>();
                if projection.is_empty() {
                    projection.push(
                        Sql::column(&alias, "__row", PhysicalType::Int, false).aliased("__row"),
                    );
                }
                let mut select = Select::new(projection);
                select.from = Some(From::aliased(rows, &alias));
                Ok((select.query(), result_columns))
            }
        }
    }

    /// The displayed value of a column on `rows`. On the facts of a part the
    /// type of the column is the type the narrowing engine gives it under the
    /// part's assumption.
    fn shown(&mut self, root: &CellId, column: &Option<CellId>, scope: &Scope) -> Result<Sql> {
        let rows = scope.rows;
        let shown = match column {
            None => self.displayed_fact(root, rows),
            Some(id) => {
                let cell = self.fetch.cell(id)?;
                let formula = &cell.formula;
                let value = &cell.result;
                let declared = value_type(value)?;
                let mut dtype = declared.clone();
                // Only a choice between alternatives is shown by the one the
                // part takes.
                let null = crate::semantic_plan::Type::builtin(
                    crate::semantic_plan::identity::BuiltinKind::Null,
                );
                let choice = matches!(
                    dtype.without_null(&null)?.logical_node(),
                    Some(crate::sets::Node::Union { .. })
                );
                if let (Some(part), true) = (self.rows(rows).part.clone(), choice) {
                    // Type the full application: its receiver can be nullable
                    // or only partially inside the function's domain.
                    let expression = match (&formula.operation, formula.inputs.as_slice()) {
                        (
                            crate::storage::cell_operation::Operation::Member(member),
                            [crate::storage::CellInput::Cell(receiver), crate::storage::CellInput::Cell(metric)],
                        ) if !member.projection => crate::semantic_plan::Expr::Apply {
                            function: *metric,
                            receiver: *receiver,
                        },
                        _ => crate::semantic_plan::Expr::Input(*id),
                    };
                    let narrowed = self
                        .evaluator
                        .expression_types_assuming(
                            &[&expression],
                            &part.assumption(),
                            &mut self.fetch,
                        )?
                        .pop()
                        .flatten();
                    if let Some(narrowed) = narrowed {
                        dtype = narrowed;
                    }
                }
                let shown = self.metric_as(formula, value, rows, &dtype)?;
                self.displayed(shown, declared, rows)
            }
        }?;
        // A projection may be moved below WHERE by later relational work.
        // Keep the surviving population on fallible display inputs too,
        // including the declared components that are placed before display.
        Ok(self.on_population(Value::plain(shown), scope).sql)
    }

    /// The select of `projection` over the rows of `scope`.
    fn select(&mut self, projection: Vec<Sql>, scope: Scope) -> Result<Query> {
        self.select_with(projection, scope, Vec::new())
    }

    /// The select of `projection` over the rows of `scope` with `clauses`
    /// after its conditions.
    fn select_with(
        &mut self,
        projection: Vec<Sql>,
        scope: Scope,
        clauses: Vec<super::relation::Clause>,
    ) -> Result<Query> {
        self.select_from(Select::new(projection), scope, clauses)
    }

    /// `select` over the rows of `scope`: its relation, joins and conditions,
    /// then `clauses`. Lookups stay in the expressions until row inputs
    /// have been assigned to all consumers.
    fn select_from(
        &mut self,
        mut select: Select,
        mut scope: Scope,
        clauses: Vec<super::relation::Clause>,
    ) -> Result<Query> {
        let Some(alias) = self.rows(scope.rows).alias().map(str::to_owned) else {
            return defect("a select over found rows");
        };
        let relation = self.read_relation(&mut scope, &alias)?;
        if let Some(key) = &self.rows(scope.rows).whole {
            select.cost_origin = self.reads.populations.get(key).cloned().unwrap_or_default();
        }
        select.from = Some(From::aliased(relation, &alias));
        select.joins = std::mem::take(&mut scope.joins);
        if !scope.conditions.is_empty() {
            select
                .clauses
                .push(super::relation::Clause::Where(std::mem::take(
                    &mut scope.conditions,
                )));
        }
        select.clauses.extend(clauses);
        Ok(select.query())
    }

    /// The relation a select reads the rows of `scope` from: the read
    /// conditions of a table read become a read variant of the table (the
    /// rows whose every row is a fact), the rest stay conditions of the
    /// scope. The rows themselves are unchanged, so values found on them are
    /// still theirs. The one owner of this step for the input of a select
    /// and for each role of a product.
    fn read_relation(
        &mut self,
        scope: &mut Scope,
        alias: &str,
    ) -> Result<super::relation::RelationRef> {
        scope
            .read_conditions
            .append(&mut scope.local_read_conditions);
        let rows = self.rows(scope.rows).clone();
        let filtered = match rows.bindings.iter().find_map(|(_, binding)| match binding {
            scope::Binding::Read { binding } if !scope.read_conditions.is_empty() => {
                Some(binding.clone())
            }
            _ => None,
        }) {
            Some(binding) => {
                self.filtered_read(&binding, &rows.relation, alias, &mut scope.read_conditions)?
            }
            None => None,
        };
        scope.conditions.append(&mut scope.read_conditions);
        let relation = filtered.unwrap_or_else(|| rows.relation.clone());
        // Only a complete filter pushed into this read can bound the
        // rows seen by lookup stages shared above the scan.
        if scope.conditions.is_empty() && scope.joins.is_empty() {
            if let (Some(key), super::relation::RelationRef::Cte(name)) = (&rows.whole, &relation) {
                if let Some(origin) = self.reads.populations.get(key) {
                    self.reads.scan_origins.insert(name.clone(), origin.clone());
                }
            }
        }
        Ok(self.row_input(scope.rows, relation, alias))
    }

    fn lower_select(&mut self, select: Select) -> Result<Query> {
        let select = {
            let planner = std::cell::RefCell::new(&mut *self);
            super::relation::hoist_lookups(select, &mut |hint| planner.borrow_mut().alias(hint))?
        };
        let planner = std::cell::RefCell::new(&mut *self);
        Ok(super::relation::finish_select(
            select,
            &mut |query, hint| planner.borrow_mut().name_cte(query, hint),
            &mut |input, target, key, fallback, carrier| {
                Ok(super::relation::temporal_lookup(
                    input,
                    target,
                    key,
                    fallback,
                    carrier,
                    &mut |query, hint| planner.borrow_mut().name_cte(query, hint),
                ))
            },
        )?)
    }

    /// A scope may feed a grouping, an earlier window and the final output.
    /// All consumers start from the same row input, which identifies the
    /// rows shared lookups extend; deciding which columns the input supplies
    /// is left to the ordinary demand walk. The input itself is a name for
    /// the relation; a role's input, or one read once, is forwarded to the
    /// relation when the query is finished.
    fn row_input(
        &mut self,
        rows: RowsId,
        relation: super::relation::RelationRef,
        alias: &str,
    ) -> super::relation::RelationRef {
        use super::relation::RelationRef;
        if !self
            .rows(rows)
            .bindings
            .iter()
            .any(|(_, binding)| matches!(binding, scope::Binding::Read { .. }))
        {
            return relation;
        }
        let key = RowInput {
            origin: self.rows(rows).origin.expect("interned rows"),
            relation: relation.clone(),
        };
        if let Some(name) = self.row_inputs.get(&key) {
            return RelationRef::Cte(name.clone());
        }
        let name = self.cte_name("rows");
        let mut select = Select::new(vec![Sql::all_columns(alias)]);
        select.from = Some(From::aliased(relation, alias));
        select.shared_rows = true;
        self.ctes.push((name.clone(), select.query()));
        self.row_inputs.insert(key, name.clone());
        RelationRef::Cte(name)
    }

    /// Named CTEs in reference order, the table reads first.
    fn finish(&mut self, root: &mut Query) -> Result<Vec<(String, Query)>> {
        self.finish_with_catalogs(root, None)
    }

    fn finish_with_catalogs(
        &mut self,
        root: &mut Query,
        catalogs: Option<&mut std::collections::BTreeSet<String>>,
    ) -> Result<Vec<(String, Query)>> {
        let stages_phase = Phase::Stages.enter();
        self.finish_metric_parts()?;
        self.finish_stages(root)?;
        self.use_live_windows(root);
        drop(stages_phase);
        let _phase = Phase::LowerRows.enter();
        let raw = dependency_order(std::mem::take(&mut self.ctes))?;
        *root = self.lower_rows(raw, root)?;
        let stages = dependency_order(std::mem::take(&mut self.ctes))?;
        let reads = std::cell::RefCell::new(HashSet::new());
        let counts = std::cell::RefCell::new(HashMap::<String, usize>::new());
        let mut record = |name: &str| {
            reads.borrow_mut().insert(name.to_owned());
            *counts.borrow_mut().entry(name.to_owned()).or_default() += 1;
        };
        root.visit_inputs(&mut record);
        for (name, query) in stages.iter().rev() {
            if reads.borrow().contains(name) {
                query.visit_inputs(&mut record);
            }
        }
        let reachable = reads.into_inner();
        if let Some(selected) = catalogs {
            self.reads.collect_catalogs(&reachable, selected);
        }
        let counts = counts.into_inner();
        // A row input passes its relation through unchanged; the shared
        // lookups it gathered are separate CTEs over it. A product role
        // reads its relation itself, so each pairing that scans the role's
        // rows is visible as a read of them.
        let forwarded = self
            .row_inputs
            .iter()
            .filter(|(_, name)| {
                self.role_inputs.contains(*name)
                    || counts.get(*name).copied().unwrap_or_default() <= 1
            })
            .map(|(input, name)| (name.clone(), input.relation.clone()))
            .collect::<HashMap<_, _>>();
        let forward = |name: &str| forwarded.get(name).cloned();
        if !forwarded.is_empty() {
            *root = root.map_ctes(&forward);
        }
        let mut ctes = std::mem::take(&mut self.reads).finish(&reachable, |roles| {
            if roles.is_empty() {
                super::relation::Shape::Product {
                    roles: None,
                    arity: 2,
                }
            } else {
                self.shape(crate::formula::ValueShape::Roles(roles.to_vec()))
            }
        })?;
        // A discarded lookup can leave behind a wildcard stage whose read
        // was also discarded. Lower only the stages of the live plan.
        ctes.extend(
            stages
                .into_iter()
                .filter(|(name, _)| reachable.contains(name) && !forwarded.contains_key(name))
                .map(|(name, query)| (name, query.map_ctes(&forward))),
        );
        Ok(ctes)
    }

    fn use_live_windows(&mut self, root: &mut Query) {
        if self.display_windows.is_empty() {
            return;
        }
        // Stages have been retained from the original demands. Replacing an
        // inline window may use an existing stage, never make a dead one live.
        let live = self
            .ctes
            .iter()
            .map(|(name, _)| name.clone())
            .collect::<HashSet<_>>();
        let mut rewrite = |mut select: Select| {
            let mut replace = Sql::rewriter(|_, node| {
                self.display_windows
                    .get(node)
                    .filter(|column| live.contains(&column.stage))
                    .map(|column| column.read.clone())
            });
            select.expressions_mut(|value| {
                if value.contains_window() {
                    replace(value);
                }
            });
            select
        };
        match &self.display_parts {
            None => *root = root.map_selects(&mut rewrite),
            Some(parts) => {
                if let Some((_, query)) = self.ctes.iter_mut().find(|(name, _)| name == parts) {
                    *query = query.map_selects(&mut rewrite);
                }
            }
        }
    }
}

fn value_type(value: &Completed) -> Result<&crate::semantic_plan::Type> {
    match &value.r#type {
        crate::semantic_plan::values::StaticType::Metric(dtype) => Ok(&dtype.result),
        _ => defect("display column is not a metric"),
    }
}

/// CTEs ordered so that each follows the CTEs it reads.
fn dependency_order(
    ctes: Vec<(String, Query)>,
) -> std::result::Result<Vec<(String, Query)>, crate::CoreError> {
    let positions = ctes
        .iter()
        .enumerate()
        .map(|(index, (name, _))| (name.as_str(), index))
        .collect::<HashMap<_, _>>();
    let mut degree = vec![0; ctes.len()];
    let mut readers = vec![Vec::new(); ctes.len()];
    let mut ready = std::collections::VecDeque::new();
    for (index, (_, query)) in ctes.iter().enumerate() {
        let mut seen = HashSet::new();
        query.visit_inputs(&mut |name| {
            if let Some(&input) = positions.get(name).filter(|&&input| seen.insert(input)) {
                readers[input].push(index);
                degree[index] += 1;
            }
        });
        if degree[index] == 0 {
            ready.push_back(index);
        }
    }
    // Keep creation order among stages that could run in the same forward
    // pass. An earlier reader of a later input belongs to the next pass.
    // Compute the pass along each edge once instead of rescanning stages.
    let mut passes = vec![0; ctes.len()];
    let mut remaining = ctes.len();
    while let Some(index) = ready.pop_front() {
        remaining -= 1;
        for &reader in &readers[index] {
            let pass = passes[index] + usize::from(reader < index);
            passes[reader] = passes[reader].max(pass);
            degree[reader] -= 1;
            if degree[reader] == 0 {
                ready.push_back(reader);
            }
        }
    }
    if remaining != 0 {
        return Err(crate::CoreError::Internal(
            "cyclic SQL stage dependencies".into(),
        ));
    }
    let last = passes.iter().copied().max().unwrap_or_default();
    let mut ordered = vec![Vec::new(); last + 1];
    for (cte, pass) in ctes.into_iter().zip(passes) {
        ordered[pass].push(cte);
    }
    Ok(ordered.into_iter().flatten().collect())
}

#[cfg(test)]
mod dependency_tests {
    use super::*;

    #[test]
    fn internal_relation_errors_are_view_diagnostics() {
        let query = Select::new(vec![Sql::int(1)]).query();
        let project = || -> Result<Vec<Sql>> { Ok(query.forward_projection("q")?) };
        let Err(failure) = project() else {
            panic!("a forwarded projection needs named columns");
        };
        assert!(matches!(
            failure.into_error(),
            crate::CoreError::Read(crate::ReadFailure::SqlPlannerDefect { .. })
        ));
    }

    #[test]
    fn nonrecursive_ctes_reject_transitive_and_self_cycles() {
        let reads = |name: &str| {
            let mut select = Select::new(vec![Sql::int(1)]);
            select.from = Some(From::plain(super::super::relation::RelationRef::Cte(
                name.into(),
            )));
            select.query()
        };
        assert!(dependency_order(vec![
            ("a".into(), reads("b")),
            ("b".into(), reads("c")),
            ("c".into(), reads("a"))
        ])
        .is_err());
        assert!(dependency_order(vec![("a".into(), reads("a"))]).is_err());
    }
}
