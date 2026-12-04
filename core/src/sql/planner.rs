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
mod apply;
mod calls;
mod display;
mod guard;
mod lookups;
mod parts;
mod reads;
mod rows;
mod scope;
mod stages;
mod stored;
mod value;
mod values;

use super::relation::{From, Query, Select};
use super::{scalar::PhysicalType, CompiledQuery, ResultColumn, ResultColumnType, Sql};
use crate::semantic_plan::values::Completed;
use crate::storage::{CellFormula, CellId, CellOverlay, ReadCells, Store};
use crate::lua_boundary::DeclarationLocation;
use scope::{Rows, RowsId, Scope};
use std::collections::{BTreeMap, HashMap, HashSet};
use value::Value;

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
            Self::NoStorage { message, .. } => message.into(),
            Self::Error(error) => error,
        }
    }
}

/// The SQL of a display request. A form the planner does not translate is
/// an error of the request.
pub(crate) fn compile(
    store: &Store,
    root: &CellId,
    columns: &[(String, Option<(CellFormula, Completed)>)],
    places: &[Option<DeclarationLocation>],
    population_place: Option<&DisplayedPopulation>,
    diagnostic_path: Option<&str>,
) -> std::result::Result<CompiledQuery, crate::CoreError> {
    super::relation::with_interning(|| {
        compile_view(store, root, columns, places, population_place, diagnostic_path)
            .map_err(Failure::into_error)
    })
}

fn compile_view(
    store: &Store,
    root: &CellId,
    columns: &[(String, Option<(CellFormula, Completed)>)],
    places: &[Option<DeclarationLocation>],
    population_place: Option<&DisplayedPopulation>,
    diagnostic_path: Option<&str>,
) -> Result<CompiledQuery> {
    let mut temporary = BTreeMap::new();
    for (_, column) in columns {
        if let Some((formula, value)) = column {
            temporary.insert(
                formula.id()?,
                crate::storage::GraphCell::new(formula.clone(), value.clone()),
            );
        }
    }
    let mut planner = Planner {
        store,
        diagnostic_path: diagnostic_path.unwrap_or("").to_owned(),
        fetch: CellOverlay {
            store,
            local: &temporary,
        },
        reads: rows::Reads::default(),
        ctes: Vec::new(),
        named_ctes: HashMap::new(),
        names: 0,
        aliases: 0,
        evaluator: crate::module_graph::cell_evaluator()?,
        shared: HashMap::new(),
        overflowable: HashSet::new(),
        parameters: Vec::new(),
        shapes: HashMap::new(),
        stages: Vec::new(),
        rows: Vec::new(),
        derived: HashMap::new(),
        found_rows: HashMap::new(),
        metric_relations: HashMap::new(),
        recovered: HashMap::new(),
        values: HashMap::new(),
    };
    let (query, result_columns) = planner.display(root, columns, places, population_place)?;
    let ctes = planner.finish(&query)?;
    Ok(CompiledQuery {
        dialect: "snowflake".into(),
        sql: super::relation::print(&ctes, &query)?,
        parameters: std::mem::take(&mut planner.parameters),
        result_columns,
    })
}

/// The SQL of a dimension displayed with the given metrics applied to it.
#[cfg(test)]
pub(crate) fn compile_metrics(
    store: &Store,
    root: &CellId,
    metrics: Vec<(String, CellId)>,
) -> std::result::Result<CompiledQuery, crate::CoreError> {
    use crate::storage::{cell_operation::Operation, CellInput};
    let mut evaluator = crate::module_graph::cell_evaluator()?;
    let mut columns = Vec::new();
    for (name, metric) in metrics {
        let formula = CellFormula {
            operation: Operation::Member(Default::default()),
            inputs: vec![CellInput::Cell(*root), CellInput::Cell(metric)],
        };
        let value = evaluator.evaluate(&formula, store.fetch())?;
        columns.push((name, Some((formula, value))));
    }
    let places = vec![None; columns.len()];
    compile(store, root, &columns, &places, None, None)
}

pub(super) struct Planner<'a> {
    store: &'a Store,
    diagnostic_path: String,
    fetch: CellOverlay<'a>,
    reads: rows::Reads,
    ctes: Vec<(String, Query)>,
    named_ctes: HashMap<Query, String>,
    /// Numbers the CTEs in creation order.
    names: usize,
    aliases: usize,
    /// The narrowing engine: decisions about parts and branches.
    evaluator: crate::semantic_plan::evaluation::Evaluator,
    /// Keys of repeated row subexpressions (`relation::share_row_expressions`).
    shared: HashMap<Sql, usize>,
    overflowable: HashSet<usize>,
    /// Parameters in the order the request lists them.
    parameters: Vec<super::Parameter>,
    /// Interned role lists of products: equal shapes compare equal.
    shapes: HashMap<crate::formula::ValueShape, usize>,
    /// Aggregation and window stages: one per grouped population, with its
    /// columns; their CTEs are built when the query is finished.
    stages: Vec<stages::Stage>,
    /// Interned rows.
    rows: Vec<Rows>,
    /// Rows derived from other rows (a binding, a part, a stage), by the
    /// rows and what was added (with the fact a product binding binds).
    derived: HashMap<(RowsId, String, Option<Value>), RowsId>,
    /// Rows reached through a lookup, by the rows of the target, the
    /// lookup and whether a fact may have no row.
    found_rows: HashMap<(RowsId, std::sync::Arc<super::relation::Lookup>, bool), RowsId>,
    /// The rows of each recovered population, interned by its key (their
    /// relation is read once per query).
    recovered: HashMap<String, RowsId>,
    /// One relation per metric, keyed by its immutable formula. Keys always
    /// use full typed identity, independently of a particular lookup probe.
    metric_relations: HashMap<CellId, apply::MetricRelation>,
    /// The translation of each cell on each rows.
    values: HashMap<(CellId, RowsId), Value>,
}

impl Planner<'_> {
    /// The types of `cells` on the facts of `part` (the narrowing engine).
    fn assuming(
        &mut self,
        cells: &[CellId],
        part: &scope::Part,
    ) -> Result<Vec<Option<crate::semantic_plan::Type>>> {
        Ok(self
            .evaluator
            .types_assuming(cells, &part.assumption(), &mut self.fetch)?)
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

    /// A named query; an equal query is the same CTE. The lookups of its
    /// selects are joined first.
    fn cte(&mut self, query: &Query, hint: &str) -> Result<super::relation::RelationRef> {
        let query = query.try_rewrite_selects(&mut |select| {
            super::relation::hoist_lookups(select, &mut |hint| self.alias(hint))
                .map(Select::query)
        })?;
        Ok(self.name_cte(&query, hint))
    }

    /// Relational operators create stages after joining their lookups.
    fn name_cte(&mut self, query: &Query, hint: &str) -> super::relation::RelationRef {
        if let Some(name) = self.named_ctes.get(query) {
            return super::relation::RelationRef::Cte(name.clone());
        }
        let name = self.cte_name(hint);
        self.record_cte(name.clone(), query.clone());
        super::relation::RelationRef::Cte(name)
    }

    fn record_cte(&mut self, name: String, query: Query) {
        self.named_ctes.entry(query.clone()).or_insert_with(|| name.clone());
        self.ctes.push((name, query));
    }

    /// A row subexpression that the relational pass may compute once.
    fn shared(&mut self, value: Sql) -> Sql {
        if !value.row_dependent() {
            return value;
        }
        let next = self.shared.len() + 1;
        let key = *self.shared.entry(value.clone()).or_insert(next);
        if value.local_failure() {
            self.overflowable.insert(key);
        }
        value.shared(key)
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
        let arity = match &shape {
            crate::formula::ValueShape::Roles(roles) => Some(roles.len()),
            crate::formula::ValueShape::Domain(_) => None,
        };
        let index = *self.shapes.entry(shape).or_insert(next);
        arity.map_or(super::relation::Shape::Identity(index), |arity| {
            super::relation::Shape::Product {
                roles: Some(index),
                arity,
            }
        })
    }

    fn alias(&mut self, prefix: &str) -> String {
        self.aliases += 1;
        format!("{prefix}{}", self.aliases)
    }

    /// Interns rows.
    fn add_rows(&mut self, rows: Rows) -> RowsId {
        self.rows.push(rows);
        self.rows.len() - 1
    }

    fn rows(&self, id: RowsId) -> &Rows {
        &self.rows[id]
    }

    /// Rows derived from `id` by `change`, once per rows and `what`.
    fn derive(&mut self, id: RowsId, what: String, change: impl FnOnce(&mut Rows)) -> RowsId {
        self.derive_with(id, what, None, change)
    }

    /// Rows derived from `id` by `change`, once per rows, `what` and the
    /// value `with` that the change adds.
    fn derive_with(
        &mut self,
        id: RowsId,
        what: String,
        with: Option<Value>,
        change: impl FnOnce(&mut Rows),
    ) -> RowsId {
        let key = (id, what, with);
        if let Some(known) = self.derived.get(&key) {
            return *known;
        }
        let mut rows = self.rows[id].clone();
        change(&mut rows);
        let derived = self.add_rows(rows);
        self.derived.insert(key, derived);
        derived
    }

    /// The rows `id` with the population `key` bound to them too.
    fn bind(&mut self, id: RowsId, key: &str, binding: scope::Binding) -> RowsId {
        if self.rows(id).binding(key) == Some(&binding) {
            return id;
        }
        // The binding of a population read from the rows is the same for
        // the same rows; a product binds a fact of its own.
        let with = match &binding {
            scope::Binding::Product { fact } => Some(fact.clone()),
            _ => None,
        };
        let key = key.to_owned();
        self.derive_with(id, format!("bind:{key}"), with, |rows| {
            rows.bindings.push((key, binding));
        })
    }

    /// The rows of all facts of the population `key` (no filter applies).
    fn whole(&mut self, id: RowsId, key: &str) -> RowsId {
        let key = key.to_owned();
        self.derive(id, format!("whole:{key}"), |rows| rows.whole = Some(key))
    }

    /// The rows of a select narrowed by a filter: no longer all facts of
    /// any population below it.
    fn filtered(&mut self, id: RowsId) -> RowsId {
        if self.rows(id).whole.is_none() {
            return id;
        }
        self.derive(id, "filtered".into(), |rows| rows.whole = None)
    }

    /// Operands read before SQL can evaluate windows must read their
    /// window values from the preceding population stage.
    fn before_window(&mut self, id: RowsId) -> RowsId {
        if self.rows(id).before_window {
            return id;
        }
        self.derive(id, "before window".into(), |rows| rows.before_window = true)
    }

    /// The rows `id` whose facts belong to `part`.
    fn in_part(&mut self, id: RowsId, part: scope::Part) -> RowsId {
        let what = format!(
            "part:{}:{:?}:{:?}:{:?}:{:?}",
            part.population.included,
            part.population.parents,
            part.population.excluded,
            part.population.domain,
            part.facts
        );
        self.derive(id, what, |rows| rows.part = Some(part))
    }

    /// The rows `id` without an assumption about a part.
    fn without_part(&mut self, id: RowsId) -> RowsId {
        if self.rows(id).part.is_none() {
            return id;
        }
        self.derive(id, "no part".into(), |rows| rows.part = None)
    }

    /// The rows `id` on which the aggregates of the groups `key` are computed.
    fn in_stage(&mut self, id: RowsId, key: &str) -> RowsId {
        let key = key.to_owned();
        self.derive(id, format!("stage:{key}"), |rows| rows.stage = Some(key))
    }

    /// The rows of the root population with one column per displayed metric:
    /// one select over its rows, or one per part joined by `UNION ALL`.
    fn display(
        &mut self,
        root: &CellId,
        columns: &[(String, Option<(CellFormula, Completed)>)],
        places: &[Option<DeclarationLocation>],
        population_place: Option<&DisplayedPopulation>,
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
                let context = place.as_ref().and_then(|place| self.store.diagnostic_place(place));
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
                                Failure::Unsupported(..) => Failure::Unsupported(form, place.clone()),
                                _ => Failure::Defect(form, place.clone()),
                            }
                        }
                        Failure::Undisplayable => Failure::Error(match &context {
                            Some(place) => crate::CoreError::from(format!(
                                "display column {name} requires a common SQL scalar type ({place})"
                            )),
                            None => display::type_error_of(name),
                        }),
                        Failure::NoStorage { message, .. }
                        | Failure::Error(crate::CoreError::Invalid(message)) => {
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
                .filter(|value| !value::always_null(value))
                .map(|value| value.physical())
                .collect::<HashSet<_>>();
            let physical = match kinds.len() {
                0 => super::scalar::PhysicalType::Text,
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
                            if !value::always_null(&value) && value.physical() != common {
                                projection[index] =
                                    super::scalar::widen(&value, value.physical(), common)?;
                            }
                        }
                        common
                    } else {
                        for (projection, _) in &mut parts {
                            let value = projection[index].clone();
                            if !value::always_null(&value)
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
        let mut result_columns = columns.iter().zip(&carriers).map(
            |((name, _), &(physical, nullable))| ResultColumn {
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
            },
        ).collect::<Vec<_>>();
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
                    let value =
                        if several && value::always_null(&value) && value.physical() != *physical {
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
            selects.push(self.select(projection, scope)?);
        }
        for parameter in population_parameters {
            self.parameter(parameter)?;
        }
        match selects.len() {
            1 => Ok((selects.pop().expect("one select"), result_columns)),
            _ => {
                let rows = self.cte(&Query::union(selects, true), "rows")?;
                let alias = self.alias("q");
                let mut projection = columns
                    .iter()
                    .zip(carriers)
                    .map(|((name, _), (physical, nullable))| {
                        Sql::column(&alias, name, physical, nullable).aliased(name)
                    })
                    .collect::<Vec<_>>();
                if projection.is_empty() {
                    projection.push(Sql::column(
                        &alias, "__row", PhysicalType::Int, false,
                    ).aliased("__row"));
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
    fn shown(
        &mut self,
        root: &CellId,
        column: &Option<(CellFormula, Completed)>,
        scope: &Scope,
    ) -> Result<Sql> {
        let rows = scope.rows;
        let shown = match column {
            None => self.displayed_fact(root, rows),
            Some((formula, value)) => {
                let mut dtype = value_type(value)?.clone();
                let shown = self.metric(formula, value, rows)?;
                // Only a choice between alternatives is shown by the one the
                // part takes.
                let null = crate::semantic_plan::Type::builtin(
                    crate::semantic_plan::identity::BuiltinKind::Null,
                );
                let choice = matches!(
                    dtype.without_null(&null)?.set_node(),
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
                        _ => crate::semantic_plan::Expr::Input(formula.id()?),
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
                self.displayed(shown, &dtype, rows)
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
    /// then `clauses`; the lookups its expressions read are joined.
    fn select_from(
        &mut self,
        mut select: Select,
        mut scope: Scope,
        clauses: Vec<super::relation::Clause>,
    ) -> Result<Query> {
        Self::share_population_guard(&select.projection, &mut scope);
        scope
            .read_conditions
            .append(&mut scope.local_read_conditions);
        let rows = self.rows(scope.rows).clone();
        let Some(alias) = rows.alias().map(str::to_owned) else {
            return defect("a select over found rows");
        };
        let read_guard = Self::read_condition(&scope).and_then(|guard| {
            let super::relation::Expression::Shared(key, _) = guard.0.as_ref() else {
                return None;
            };
            let mut used = false;
            for value in select.projection.iter().chain(&scope.conditions).chain(
                clauses
                    .iter()
                    .flat_map(super::relation::Clause::expressions),
            ) {
                value.visit_shared(&mut HashSet::new(), &mut |candidate, _| {
                    used |= candidate == *key
                });
            }
            used.then(|| key.clone())
        });
        let filtered = match rows.bindings.iter().find_map(|(_, binding)| match binding {
            scope::Binding::Read { binding } if !scope.read_conditions.is_empty() => {
                Some(binding.clone())
            }
            _ => None,
        }) {
            Some(binding) => self.filtered_read(
                &binding,
                &rows.relation,
                &alias,
                scope.read_conditions.clone(),
                read_guard.is_some(),
            )?,
            None => None,
        };
        let (relation, guard_column) = match filtered {
            Some((relation, guard_column)) => {
                scope.read_conditions.clear();
                (relation, guard_column)
            }
            None => {
                scope.conditions.append(&mut scope.read_conditions);
                (rows.relation.clone(), None)
            }
        };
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
        if let (Some(key), Some(column)) = (&read_guard, guard_column) {
            select.expressions_mut(|value| {
                *value = value.replace_shared(&|candidate| {
                    (candidate == *key).then(|| {
                        Sql::column(&alias, &column, super::scalar::PhysicalType::Bool, true)
                    })
                });
            });
        }
        let select = {
            let planner = std::cell::RefCell::new(&mut *self);
            super::relation::hoist_lookups(select, &mut |hint| planner.borrow_mut().alias(hint))?
        };
        let overflowable = self.overflowable.clone();
        let planner = std::cell::RefCell::new(&mut *self);
        Ok(super::relation::finish_select(
            select,
            &|key| overflowable.contains(&key),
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

    /// Named CTEs in reference order, the table reads first.
    fn finish(
        &mut self,
        root: &Query,
    ) -> std::result::Result<Vec<(String, Query)>, crate::CoreError> {
        self.finish_stages(root).map_err(Failure::into_error)?;
        let stages = dependency_order(std::mem::take(&mut self.ctes))?;
        let reads = std::cell::RefCell::new(HashSet::new());
        let record = |name: &str| {
            reads.borrow_mut().insert(name.to_owned());
            None
        };
        root.map_ctes(&record);
        for (name, query) in stages.iter().rev() {
            if reads.borrow().contains(name) {
                query.map_ctes(&record);
            }
        }
        let reachable = reads.into_inner();
        let overflowable = |key| self.overflowable.contains(&key);
        let mut ctes =
            std::mem::take(&mut self.reads).finish(&reachable, &overflowable)?;
        // A discarded lookup can leave behind a wildcard stage whose read
        // was also discarded. Lower only the stages of the live plan.
        ctes.extend(stages.into_iter().filter(|(name, _)| reachable.contains(name)));
        Ok(ctes)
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
    let names = ctes
        .iter()
        .map(|(name, _)| name.clone())
        .collect::<HashSet<_>>();
    let reads = ctes
        .iter()
        .map(|(_, query)| {
            let found = std::cell::RefCell::new(Vec::new());
            query.map_ctes(&|name| {
                if names.contains(name) {
                    found.borrow_mut().push(name.to_owned());
                }
                None
            });
            found.into_inner()
        })
        .collect::<Vec<_>>();
    let mut done = HashSet::new();
    let mut ordered = Vec::new();
    let mut pending = ctes.into_iter().zip(reads).collect::<Vec<_>>();
    while !pending.is_empty() {
        let before = pending.len();
        let mut rest = Vec::new();
        for ((name, query), reads) in pending {
            if reads.iter().all(|read| done.contains(read)) {
                done.insert(name.clone());
                ordered.push((name, query));
            } else {
                rest.push(((name, query), reads));
            }
        }
        if rest.len() == before {
            return Err(crate::CoreError::Internal(
                "cyclic SQL stage dependencies".into(),
            ));
        }
        pending = rest;
    }
    Ok(ordered)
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
