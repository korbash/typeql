//! Queries of data tests (docs/data-validation.md §3). The facts of the
//! tested table are the display of its population by the ordinary planner:
//! the same read, condition on rows and exclusion of a NULL key. Values are
//! columns read by implementation cells over that read, the columns a test
//! checks without their promise; membership in a type is the cell of
//! `x:is(T)`. This module adds only the shape of the relation over those
//! rows: a filter, or a grouping read by an outer filter on its count.
use super::fact_predicate::FactCheck;
use super::planner::{compile_test, Untrusted, Wrap};
use super::relation::{Call, Clause, From, Query, RelationRef, Select, Unary};
use super::{scalar::PhysicalType, CompiledQuery, ResultColumn, ResultColumnType, Sql};
use crate::data_tests::{untrusted_type, TestQuery, TestRelation};
use crate::semantic_plan::{evaluation::Evaluator, identity::BuiltinKind, values::Value, Type};
use crate::storage::{
    cell_operation::{Argument, Member, Method, Operation},
    CellFormula, CellId, CellInput, CellOverlay, GraphCell, Store,
};
use std::collections::BTreeMap;
use std::sync::Arc;

type Result<T> = std::result::Result<T, crate::CoreError>;

/// The column of the membership check of `OutsideType`.
const CHECK: &str = "__typeql_check";

/// Implementation cells of one test, kept outside the store.
struct Cells<'s> {
    store: &'s Store,
    local: BTreeMap<CellId, Arc<GraphCell>>,
    evaluator: Evaluator,
}

impl Cells<'_> {
    fn put(&mut self, formula: CellFormula) -> Result<CellId> {
        let id = formula.id()?;
        if self.local.contains_key(&id) || self.store.cell(&id).is_some() {
            return Ok(id);
        }
        let value = crate::cell_evaluation::evaluate(
            &mut self.evaluator,
            &formula,
            CellOverlay {
                store: self.store,
                local: &self.local,
            },
        )?;
        if let Value::Error(cause) = &value.value {
            return Err(cause.clone().into());
        }
        self.local.insert(id, GraphCell::new(formula, value));
        Ok(id)
    }

    fn cells(cells: impl IntoIterator<Item = CellId>) -> Vec<CellInput> {
        cells.into_iter().map(CellInput::Cell).collect()
    }
}

struct Pending {
    direct: Option<CellId>,
    demands: Vec<Arc<crate::recoverability::ReferenceDemand>>,
    value: CellId,
    valid: CellId,
}

/// Temporary implementation of a publication's own row condition. No
/// recovery or query decision is consulted, even for an optional table.
struct TestRows<'c, 's> {
    cells: &'c mut Cells<'s>,
    read: CellId,
    selection: CellId,
    row: CellId,
    slots: BTreeMap<String, CellId>,
    rewritten: BTreeMap<CellId, CellId>,
    domain: CellId,
    pending: Option<Vec<Pending>>,
}

impl TestRows<'_, '_> {
    /// Typed intermediate on this read. Only the constrained lookup can
    /// supply its value. Never add it to the physical table schema.
    fn intermediate(&mut self, name: String, dtype: &Type) -> Result<CellId> {
        if let Some(row) = self
            .cells
            .local
            .get(&self.row)
            .cloned()
            .or_else(|| self.cells.store.cell(&self.row))
        {
            if matches!(&row.formula.operation, Operation::Composition(names) if names.iter().any(|physical|physical.eq_ignore_ascii_case(&name)))
            {
                return Err(crate::CoreError::UnavailableReference(
                    "временная ссылка совпадает с физической колонкой".into(),
                ));
            }
        }
        let dtype =
            crate::module_graph::type_cell_for(dtype, &mut |formula| self.cells.put(formula))?;
        let column = self.cells.put(CellFormula {
            operation: Operation::RowColumn(name.clone()),
            inputs: Cells::cells([self.domain, dtype]),
        })?;
        let row = self.cells.put(CellFormula {
            operation: Operation::Composition(vec![name.clone()]),
            inputs: Cells::cells([column]),
        })?;
        self.cells.put(CellFormula {
            operation: Operation::ImplementationColumn(name),
            inputs: Cells::cells([self.read, self.selection, row]),
        })
    }

    fn column_value(&mut self, name: &str) -> Result<CellId> {
        self.cells.put(CellFormula {
            operation: Operation::ImplementationColumn(name.into()),
            inputs: Cells::cells([self.read, self.selection, self.row]),
        })
    }
}

impl crate::module_graph::derivation::RowExpression for TestRows<'_, '_> {
    fn substitutions(&mut self) -> &mut BTreeMap<CellId, CellId> {
        &mut self.rewritten
    }

    fn physical_column(&mut self, name: &str) -> Result<CellId> {
        self.column_value(name)
    }
}

impl TestRows<'_, '_> {
    /// Unfold only the supplied equations. A test can narrow this set
    /// without implementing its own recovery or inverse rules.
    fn rewrite<'a>(
        &mut self,
        equations: impl Iterator<Item = &'a crate::storage::bindings::equations::Equation>,
        targets: &[CellId],
    ) -> Result<Vec<Option<CellId>>> {
        self.rewrite_with_fields(equations, targets, None)
    }

    fn rewrite_with_fields<'a>(
        &mut self,
        equations: impl Iterator<Item = &'a crate::storage::bindings::equations::Equation>,
        targets: &[CellId],
        fields: Option<&std::collections::BTreeSet<CellId>>,
    ) -> Result<Vec<Option<CellId>>> {
        self.with_deriver(equations, targets, |deriver, rows, mut values| {
            if let Some(fields) = fields {
                values.retain_fields(fields);
            }
            targets
                .iter()
                .map(|target| deriver.rewrite(target, rows, &values))
                .collect()
        })
    }

    fn with_deriver<'a, T>(
        &mut self,
        equations: impl Iterator<Item = &'a crate::storage::bindings::equations::Equation>,
        targets: &[CellId],
        derive: impl FnOnce(
            &mut crate::recoverability::Deriver<'_, '_>,
            &mut Self,
            crate::recoverability::DeterminedValues,
        ) -> Result<T>,
    ) -> Result<T> {
        let store = self.cells.store;
        let selection = equations
            .map(|slot| (slot.label.clone(), slot.target))
            .collect::<Vec<_>>();
        // A path relative to a recovered fact can include temporary
        // applications of existing selected declarations.
        let local = if targets.iter().any(|id| self.cells.local.contains_key(id)) {
            self.cells.local.clone()
        } else {
            BTreeMap::new()
        };
        let mut fetch = CellOverlay {
            store,
            local: &local,
        };
        let columns = crate::module_graph::derivation::stored_columns(
            store,
            &selection,
            &self.slots,
            &mut fetch,
        )?;
        let mut names = |cell: &CellId| crate::module_graph::metric_name(store, cell);
        let mut deriver = crate::recoverability::Deriver {
            columns: &columns,
            fetch: &mut fetch,
            names: &mut names,
        };
        let values = deriver.unfold()?;
        derive(&mut deriver, self, values)
    }

    fn population(&mut self, relation: &TestRelation<'_>) -> Result<CellId> {
        if relation.conditions.is_empty() {
            return Ok(self.read);
        }
        let mut population = self.read;
        for predicate in self.rewrite(relation.equations.iter(), &relation.conditions)? {
            let Some(predicate) = predicate else {
                if !relation.representation.row_inverse.is_empty() {
                    return Err(crate::CoreError::UnavailableReference(
                        "условие with_inverse нельзя вычислить по колонкам этой таблицы".into(),
                    ));
                }
                // Rule 7: an unrepresented subset predicate has no row
                // filter. The declared table itself enumerates that subset.
                continue;
            };
            population = self.cells.put(CellFormula {
                operation: Operation::Call {
                    method: Method::Filter,
                    arguments: vec![Argument::Input(1)],
                },
                inputs: Cells::cells([population, predicate]),
            })?;
        }
        Ok(population)
    }
}

impl crate::recoverability::Build for TestRows<'_, '_> {
    fn follows_references(&self) -> bool {
        self.pending.is_some()
    }

    fn rejects_probe(&self, error: &crate::CoreError) -> bool {
        !error.invalidates_data_test()
    }

    fn linked(
        &mut self,
        direct: Option<CellId>,
        demands: Vec<crate::recoverability::ReferenceDemand>,
    ) -> Result<Option<CellId>> {
        let Some(pending) = &self.pending else {
            return Ok(direct);
        };
        let demands = demands.into_iter().map(Arc::new).collect::<Vec<_>>();
        let Some(first) = demands.first() else {
            return Ok(direct);
        };
        if let Some(known) = pending
            .iter()
            .find(|p| p.direct == direct && p.demands == demands)
        {
            return Ok(Some(known.value));
        }
        // Alternatives share one typed result and one validity field.
        // Only the selected probe participates in the final lookup.
        let alternatives = demands
            .iter()
            .map(|d| {
                (
                    d.probe,
                    d.key,
                    d.domain,
                    d.membership.as_ref().map(|(domain, _)| *domain),
                    &d.path,
                )
            })
            .collect::<Vec<_>>();
        let signature = CellId::digest(&crate::canonical::key(&(direct, alternatives))?);
        let metric = first
            .path
            .last()
            .ok_or_else(|| crate::CoreError::Internal("missing selected metric".into()))?;
        let crate::semantic_plan::values::StaticType::Metric(dtype) =
            self.cells.store.require_result(metric)?.r#type
        else {
            return Ok(direct);
        };
        let (carrier, read) = untrusted_type(&dtype.result)?;
        if read != crate::data_tests::ReadAs::Carrier {
            return Ok(direct);
        }
        let value = self.intermediate(format!("__lookup_{signature}"), &carrier)?;
        let valid = self.intermediate(
            format!("__valid_{signature}"),
            &Type::builtin(BuiltinKind::Bool),
        )?;
        self.pending
            .as_mut()
            .ok_or_else(|| {
                crate::CoreError::Internal("reference demand outside independent read".into())
            })?
            .push(Pending {
                direct,
                demands,
                value,
                valid,
            });
        Ok(Some(value))
    }

    fn complete(&mut self, formula: CellFormula) -> Result<CellId> {
        if matches!(
            formula.operation,
            Operation::Call {
                method: Method::Inverse,
                ..
            } | Operation::DiscriminatedInverse
        ) {
            return Err(crate::CoreError::UnavailableReference(
                "условию на строки нужен независимый обратный поиск".into(),
            ));
        }
        self.cells.put(formula)
    }

    fn column(&mut self, name: &str) -> Result<CellId> {
        match self.slots.get(name) {
            Some(&expression) => {
                use crate::module_graph::derivation::RowExpression;
                self.over_read(self.cells.store, expression)
            }
            None => self.column_value(name),
        }
    }

    fn literal(&mut self, value: &crate::datum::Datum) -> Result<CellId> {
        let dtype = self
            .cells
            .evaluator
            .builtin(value.scalar_builtin()?)
            .ok_or("missing scalar type")?
            .literal(value)?;
        let dtype =
            crate::module_graph::type_cell_for(&dtype, &mut |formula| self.cells.put(formula))?;
        self.cells.put(CellFormula {
            operation: Operation::Literal(value.clone()),
            inputs: Cells::cells([dtype]),
        })
    }

    fn read(&self) -> CellId {
        self.read
    }

    fn restrict(&mut self, _: CellId, _: &Type) -> Result<CellId> {
        Err(crate::CoreError::UnavailableReference(
            "условию на строки нужен независимый ключ подмножества".into(),
        ))
    }
}

pub(crate) mod crosschecks;
pub(crate) mod derived;
mod equations;
pub(crate) mod fact_predicate;
pub(crate) mod history;
pub(in crate::sql) mod integrity;
pub(crate) mod scope;

use crate::data_tests::batch::{inputs, Batch};
use crate::statistics::{Check, Counter, CounterSource, Evidence, Job, ObservationKey, Origin};

#[derive(Clone, Copy)]
enum RowSource {
    Independent,
    Incoming,
}

fn test_rows<'c, 's>(
    cells: &'c mut Cells<'s>,
    relation: &TestRelation<'_>,
) -> Result<(TestRows<'c, 's>, Untrusted)> {
    rows_with_carriers(cells, relation, RowSource::Independent)
}

fn rows_with_carriers<'c, 's>(
    cells: &'c mut Cells<'s>,
    relation: &TestRelation<'_>,
    source: RowSource,
) -> Result<(TestRows<'c, 's>, Untrusted)> {
    let store = cells.store;
    let representation = relation.representation;
    let domain = representation.domain.cell(store)?;
    let selection = representation.selection.cell(store)?;
    let read = cells.put(CellFormula {
        operation: Operation::ImplementationRead(relation.binding.into()),
        inputs: Cells::cells([domain]),
    })?;
    let mut untrusted = Untrusted {
        scope: None,
        links: Default::default(),
        scan: crate::storage::bindings::constraints::ReadConstraint::pinned(representation)?,
        binding: relation.binding.into(),
        columns: BTreeMap::new(),
        null_keys: true,
    };
    // The read keeps the condition on its key: the key is read untrusted too.
    for column in relation
        .columns
        .keys()
        .filter(|c| !representation.unused.contains(*c))
    {
        let declared = relation
            .columns
            .get(column)
            .ok_or_else(|| format!("column {column} is not a physical column of the table"))?;
        // Ingestion checks the physical class separately for every raw value.
        // Keep its integer carrier, but no narrower promise. Independent
        // tests must still admit fractional inputs.
        let carrier = if matches!(source, RowSource::Incoming)
            && PhysicalType::logical(declared)? == PhysicalType::Int
        {
            store
                .sdk_types()
                .require("Integer")?
                .union(&Type::builtin(BuiltinKind::Null))?
        } else {
            untrusted_type(declared)?.0
        };
        untrusted.columns.insert(column.clone(), carrier);
    }
    // Type the checked inputs as nullable carriers before building *any*
    // expression over them, including the table's row predicate. Testing a
    // value after first typing it as the promised literal would be tautological.
    let mut declared = crate::storage::bindings::row_columns(store, representation)?
        .into_iter()
        .collect::<BTreeMap<_, _>>();
    for (column, widened) in &untrusted.columns {
        let dtype = crate::module_graph::type_cell_for(widened, &mut |formula| cells.put(formula))?;
        let typed = cells.put(CellFormula {
            operation: Operation::RowColumn(column.clone()),
            inputs: Cells::cells([domain, dtype]),
        })?;
        declared.insert(column.clone(), typed);
    }
    let row = cells.put(CellFormula {
        operation: Operation::Composition(declared.keys().cloned().collect()),
        inputs: Cells::cells(declared.into_values()),
    })?;
    let rows = TestRows {
        domain,
        pending: None,
        cells,
        read,
        selection,
        row,
        slots: relation
            .equations
            .iter()
            .filter_map(|eq| eq.expression.map(|id| (eq.label.clone(), id)))
            .collect(),
        rewritten: BTreeMap::new(),
    };
    Ok((rows, untrusted))
}

fn cells_for(store: &Store) -> Result<Cells<'_>> {
    Ok(Cells {
        store,
        local: BTreeMap::new(),
        evaluator: Evaluator::new(&store.sdk_types())?,
    })
}

fn member(cells: &mut Cells<'_>, population: CellId, name: &str, metric: CellId) -> Result<CellId> {
    cells.put(CellFormula {
        operation: Operation::Member(Member {
            name: Some(name.into()),
            ..Default::default()
        }),
        inputs: Cells::cells([population, metric]),
    })
}

fn membership(cells: &mut Cells<'_>, value: CellId, declared: &Type) -> Result<CellId> {
    let null = Type::builtin(BuiltinKind::Null);
    let target =
        crate::module_graph::type_cell_for(&declared.without_null(&null)?, &mut |formula| {
            cells.put(formula)
        })?;
    cells.put(CellFormula {
        operation: Operation::Call {
            method: Method::Is,
            arguments: vec![Argument::Dimension(1)],
        },
        inputs: Cells::cells([value, target]),
    })
}

/// The SQL of `query` over the facts of `relation`.
pub(crate) fn compile(
    store: &Store,
    relation: &TestRelation<'_>,
    query: &TestQuery,
    previous: Option<&scope::Previous>,
) -> Result<CompiledQuery> {
    compile_query(store, relation, query, false, previous)
}

fn compile_query(
    store: &Store,
    relation: &TestRelation<'_>,
    query: &TestQuery,
    count: bool,
    previous: Option<&scope::Previous>,
) -> Result<CompiledQuery> {
    let mut cells = cells_for(store)?;
    let (mut rows, mut untrusted) = test_rows(&mut cells, relation)?;
    untrusted.null_keys = matches!(query, TestQuery::NullKey { .. });
    if let Some(previous) = previous {
        untrusted.scope = scope::PhysicalScope::plan(previous, relation, Some(query))?;
    }
    // The columns the rows are shown with: the key, then the checked one.
    let (checked, check) = match query {
        TestQuery::Fact(check) => (check.checked_columns().cloned().collect(), None),
        TestQuery::Repeated { columns, .. } => (columns.clone(), None),
        TestQuery::NotOne => (vec![], None),
        TestQuery::NullKey { column }
        | TestQuery::Null { column }
        | TestQuery::OutsideGraph { column, .. } => (vec![column.clone()], None),
        TestQuery::OutsideType { column, declared } => {
            (vec![column.clone()], Some((column, declared)))
        }
    };
    let mut shown = match query {
        TestQuery::Repeated { .. } | TestQuery::NotOne | TestQuery::NullKey { .. } => vec![],
        _ => relation.key.clone(),
    };
    for column in &checked {
        if !shown.contains(column) {
            shown.push(column.clone());
        }
    }
    let population = rows.population(relation)?;
    let mut values = BTreeMap::new();
    for column in &shown {
        values.insert(column.clone(), rows.column_value(column)?);
    }
    let mut columns = Vec::new();
    for column in &shown {
        columns.push((
            column.clone(),
            Some(member(&mut cells, population, column, values[column])?),
        ));
    }
    if let Some((column, declared)) = check {
        let is = membership(&mut cells, values[column], declared)?;
        let name = free_name(CHECK, &shown);
        columns.push((
            name.clone(),
            Some(member(&mut cells, population, &name, is)?),
        ));
    }
    let key = relation.key.clone();
    compile_test(
        store,
        &cells.local,
        &population,
        &columns,
        &untrusted,
        |wrap, facts, shown| {
            let (query, output) = shape(store, wrap, facts, shown, query, &key)?;
            if !count {
                return Ok((query, output));
            }
            let violations = wrap.cte(query, "violations");
            let mut select = Select::new(vec![count_if(vec![]).aliased("C0")]);
            select.from = Some(From::aliased(violations, "v"));
            Ok((select.query(), vec![counter_column("C0")]))
        },
    )
}

/// `wanted`, or with the numeric suffix the printer gives equal names in one
/// relation (names compared without case), so that it differs from `taken`.
fn free_name(wanted: &str, taken: &[String]) -> String {
    let taken = taken
        .iter()
        .map(|name| name.to_lowercase())
        .collect::<std::collections::HashSet<_>>();
    let mut name = wanted.to_owned();
    let mut next = 1;
    while taken.contains(&name.to_lowercase()) {
        next += 1;
        name = format!("{wanted}_{next}");
    }
    name
}

fn physical(kind: ResultColumnType) -> PhysicalType {
    match kind {
        ResultColumnType::Bool => PhysicalType::Bool,
        ResultColumnType::Integer => PhysicalType::Int,
        ResultColumnType::Number => PhysicalType::Decimal,
        ResultColumnType::Double => PhysicalType::Double,
        ResultColumnType::String => PhysicalType::Text,
        ResultColumnType::Day => PhysicalType::Date,
        ResultColumnType::DateTime => PhysicalType::Timestamp,
        ResultColumnType::Time => PhysicalType::Time,
        ResultColumnType::Variant => PhysicalType::Variant,
    }
}

/// The relation of a test over the CTE of its facts.
fn shape(
    store: &Store,
    wrap: &mut Wrap<'_, '_>,
    facts: Query,
    shown: &[ResultColumn],
    query: &TestQuery,
    key: &[String],
) -> Result<(Query, Vec<ResultColumn>)> {
    let facts = wrap.cte(facts, "facts");
    let read = |alias: &str, name: &str| -> Result<(Sql, ResultColumn)> {
        let column = shown
            .iter()
            .find(|column| column.name == name)
            .ok_or_else(|| {
                crate::CoreError::Internal(format!("data test column {name} is not shown"))
            })?;
        Ok((
            Sql::column(alias, name, physical(column.kind), true),
            ResultColumn {
                name: name.into(),
                kind: column.kind,
                nullable: true,
            },
        ))
    };
    let select = |projection: Vec<Sql>, from: RelationRef, alias: &str, conditions: Vec<Sql>| {
        let mut select = Select::new(projection);
        select.from = Some(From::aliased(from, alias));
        if !conditions.is_empty() {
            select.clauses.push(Clause::Where(conditions));
        }
        select
    };
    let count = || Sql::call(Call::Count, [Sql::int(1)]).group_aggregate();
    // The count is named apart from the columns beside it.
    let beside = match query {
        TestQuery::Repeated { columns, .. } => columns.as_slice(),
        _ => &[],
    };
    let counted = ResultColumn {
        name: free_name("ROWS", beside),
        kind: ResultColumnType::Integer,
        nullable: false,
    };
    Ok(match query {
        // Values carried by several facts: a grouped step, then a filter on
        // its count.
        TestQuery::Repeated { columns, nonnull } => {
            let mut keys = Vec::new();
            let mut result = Vec::new();
            for column in columns {
                let (value, described) = read("f", column)?;
                keys.push(value);
                result.push(described);
            }
            let conditions = match nonnull {
                true => keys
                    .iter()
                    .map(|value| value.clone().is_null(true))
                    .collect(),
                false => vec![],
            };
            let mut projection = keys
                .iter()
                .zip(columns)
                .map(|(value, name)| value.clone().aliased(name))
                .collect::<Vec<_>>();
            projection.push(count().aliased(&counted.name));
            let mut grouped = select(projection, facts, "f", conditions);
            if !keys.is_empty() {
                grouped.clauses.push(Clause::Group(keys));
            }
            let groups = wrap.cte(grouped.query(), "repeated");
            let mut projection = Vec::new();
            for column in &result {
                projection.push(
                    Sql::column("g", &column.name, physical(column.kind), true)
                        .aliased(&column.name),
                );
            }
            let rows = Sql::column("g", &counted.name, PhysicalType::Int, false);
            projection.push(rows.clone().aliased(&counted.name));
            let repeated = Sql::binary(crate::formula::Operator::Greater, rows, Sql::int(1), false);
            result.push(counted);
            (
                select(projection, groups, "g", vec![repeated]).query(),
                result,
            )
        }
        TestQuery::NotOne => {
            let total = select(vec![count().aliased(&counted.name)], facts, "f", vec![]);
            let total = wrap.cte(total.query(), "facts_count");
            let rows = Sql::column("g", &counted.name, PhysicalType::Int, false);
            let other = Sql::binary(
                crate::formula::Operator::NotEqual,
                rows.clone(),
                Sql::int(1),
                false,
            );
            (
                select(vec![rows.aliased(&counted.name)], total, "g", vec![other]).query(),
                vec![counted],
            )
        }
        TestQuery::Fact(check) => {
            // Show exactly what was stored, including inputs of the
            // predicate and the unmasked left side of the equation.
            let mut projection = Vec::new();
            let mut result = Vec::new();
            for column in shown {
                let (value, described) = read("f", &column.name)?;
                projection.push(value.aliased(&column.name));
                result.push(described);
            }
            if projection.is_empty() {
                projection.push(Sql::int(1).aliased("VIOLATION"));
                result.push(counter_column("VIOLATION"));
            }
            let bad = check.violation(store, |name| displayed(shown, name))?;
            (select(projection, facts, "f", vec![bad]).query(), result)
        }
        TestQuery::NullKey { column }
        | TestQuery::Null { column }
        | TestQuery::OutsideType { column, .. }
        | TestQuery::OutsideGraph { column, .. } => {
            // The input of an individual check already excludes a missing
            // key, except for NullKey. The summary guards the same predicate
            // explicitly because both populations share a scan there.
            let predicate = match query {
                TestQuery::OutsideType { .. } => Predicate::Outside(
                    column.clone(),
                    shown.last().ok_or("missing membership")?.name.clone(),
                ),
                TestQuery::OutsideGraph { vertices, .. } => {
                    Predicate::OutsideGraph(column.clone(), vertices.clone())
                }
                _ => Predicate::Null(column.clone()),
            };
            let condition = predicate.conditions(store, shown, None)?;
            // The key of the row, then the checked value.
            let mut output = match query {
                TestQuery::NullKey { .. } => vec![],
                _ => key.to_vec(),
            };
            let outside = matches!(
                query,
                TestQuery::OutsideType { .. } | TestQuery::OutsideGraph { .. }
            );
            if (output.is_empty() || outside) && !output.contains(column) {
                output.push(column.clone());
            }
            let mut projection = Vec::new();
            let mut result = Vec::new();
            for name in &output {
                let (value, described) = read("f", name)?;
                projection.push(value.aliased(name));
                result.push(described);
            }
            (select(projection, facts, "f", condition).query(), result)
        }
    })
}

// COUNT of a nullable 1 returns zero on empty input, including a grouped
// violation relation that has no offending keys.
fn count_if(predicates: Vec<Sql>) -> Sql {
    let v = if predicates.is_empty() {
        Sql::int(1)
    } else {
        Sql::case(
            [(Sql::predicates(true, true, predicates), Sql::int(1))],
            Sql::null(),
        )
    };
    Sql::call(Call::Count, [v]).group_aggregate()
}

fn counter_column(name: &str) -> ResultColumn {
    ResultColumn {
        name: name.into(),
        kind: ResultColumnType::Integer,
        nullable: false,
    }
}

pub(crate) fn full_count(database: &str, table: &str) -> Result<String> {
    super::relation::with_interning(|| {
        let mut select = Select::new(vec![count_if(vec![]).aliased("C0")]);
        select.from = Some(From::aliased(
            RelationRef::Table(crate::storage::bindings::constraints::scan(database, table)),
            "t",
        ));
        super::relation::normalize(&[], &select.query(), &Default::default(), &[])?.print()
    })
}

#[derive(Default)]
struct Summary {
    checks: Vec<(Check, CellId, Vec<(String, CellId)>)>,
    observations: Vec<(CounterSource, CellId)>,
}

impl Summary {
    fn violation(&mut self, check: Check, predicate: CellId, columns: Vec<(String, CellId)>) {
        self.checks.push((check, predicate, columns));
    }
    fn observation(&mut self, source: CounterSource, predicate: CellId) {
        self.observations.push((source, predicate));
    }
}

/// Give one alias to each projected value. Multiple assertions can share
/// both a projected value and the counter over it.
#[derive(Default)]
struct Projection {
    columns: Vec<(String, Option<CellId>)>,
    values: BTreeMap<CellId, String>,
}

impl Projection {
    fn add(
        &mut self,
        cells: &mut Cells<'_>,
        population: CellId,
        name: &str,
        id: CellId,
    ) -> Result<String> {
        if let Some(alias) = self.values.get(&id) {
            return Ok(alias.clone());
        }
        let alias = free_name(
            name,
            &self
                .columns
                .iter()
                .map(|(name, _)| name.clone())
                .collect::<Vec<_>>(),
        );
        self.columns
            .push((alias.clone(), Some(member(cells, population, &alias, id)?)));
        self.values.insert(id, alias.clone());
        Ok(alias)
    }
}

fn displayed(shown: &[ResultColumn], name: &str) -> Result<Sql> {
    let column = shown
        .iter()
        .find(|c| c.name == name)
        .ok_or("missing summary column")?;
    Ok(Sql::column("f", name, physical(column.kind), true))
}

fn counterexamples(
    rows: &mut TestRows<'_, '_>,
    population: CellId,
    relation: &TestRelation<'_>,
    untrusted: &Untrusted,
    predicate: CellId,
    output: Vec<(String, CellId)>,
) -> Result<CompiledQuery> {
    let mut values = Projection::default();
    for column in &relation.key {
        let id = rows.column_value(column)?;
        values.add(rows.cells, population, column, id)?;
    }
    for (name, id) in output {
        values.add(rows.cells, population, &name, id)?;
    }
    let take = values.columns.len();
    let alias = values.add(rows.cells, population, CHECK, predicate)?;
    compile_test(
        rows.cells.store,
        &rows.cells.local,
        &population,
        &values.columns,
        untrusted,
        |wrap, facts, shown| {
            let mut projection = vec![];
            for c in &shown[..take] {
                projection.push(displayed(shown, &c.name)?.aliased(&c.name));
            }
            let mut result = shown[..take].to_vec();
            if projection.is_empty() {
                projection.push(Sql::int(1).aliased("VIOLATION"));
                result.push(counter_column("VIOLATION"));
            }
            let mut select = Select::new(projection);
            select.from = Some(From::aliased(wrap.cte(facts, "facts"), "f"));
            select
                .clauses
                .push(Clause::Where(vec![displayed(shown, &alias)?]));
            Ok((select.query(), result))
        },
    )
}

fn job(
    store: &Store,
    relation: &TestRelation<'_>,
    compiled: CompiledQuery,
    sources: Vec<CounterSource>,
) -> Result<Job> {
    let inputs = inputs(store, relation.binding, relation.representation)?;
    let id = crate::data_tests::fingerprint(&(&inputs, &sources))?;
    let columns = sources
        .into_iter()
        .enumerate()
        .map(|(i, source)| Counter {
            column: format!("C{i}"),
            source,
        })
        .collect();
    Ok(Job {
        id,
        sql: compiled.sql,
        parameters: compiled.parameters,
        inputs,
        columns,
    })
}

#[derive(Clone, PartialEq, Eq)]
enum Predicate {
    NullKey(String),
    Null(String),
    Outside(String, String),
    OutsideGraph(String, Vec<String>),
    Fact(Arc<FactCheck>, BTreeMap<String, String>),
    Flag(String),
    Facts,
    All,
}

impl Predicate {
    fn conditions(
        &self,
        store: &Store,
        shown: &[ResultColumn],
        key: Option<&str>,
    ) -> Result<Vec<Sql>> {
        let mut conditions = vec![];
        if !matches!(self, Self::NullKey(_) | Self::All) {
            if let Some(key) = key {
                conditions.push(displayed(shown, key)?.is_null(true));
            }
        }
        match self {
            Self::NullKey(column) | Self::Null(column) => {
                conditions.push(displayed(shown, column)?.is_null(false))
            }
            Self::Outside(column, test) => {
                conditions.push(displayed(shown, column)?.is_null(true));
                conditions.push(Sql::unary(Unary::Not, displayed(shown, test)?, false));
            }
            Self::OutsideGraph(column, vertices) => {
                let value = displayed(shown, column)?;
                conditions.push(value.clone().is_null(true));
                if !vertices.is_empty() {
                    // NULLIF(x, NULL) preserves the actual value and storage
                    // class. In SQLite the expression drops the source column's
                    // implicit collation, so even NOCASE compares in binary.
                    let exact = Sql::call(Call::NullIf, [value, Sql::null()]);
                    let known = Sql::in_list(exact, vertices.iter().map(Sql::text), true);
                    conditions.push(Sql::unary(Unary::Not, known, false));
                }
            }
            Self::Fact(check, aliases) => {
                conditions.push(check.violation(store, |name| {
                    let alias = aliases.get(name).ok_or_else(|| {
                        crate::CoreError::Internal(format!("missing fact input {name}"))
                    })?;
                    displayed(shown, alias)
                })?);
            }
            Self::Flag(name) => conditions.push(displayed(shown, name)?),
            Self::Facts | Self::All => {}
        }
        Ok(conditions)
    }
}

fn counterexample_evidence(result: Result<CompiledQuery>) -> Result<Evidence> {
    match result {
        Ok(compiled) => Ok(Evidence::Sql {
            sql: compiled.sql,
            parameters: compiled.parameters,
        }),
        Err(error) => Ok(Evidence::NoEvidence {
            reason: error.data_test_reason()?,
        }),
    }
}

#[test]
fn summary_data_test_failures() -> Result<()> {
    crate::data_tests::failures::check(|error| counterexample_evidence(Err(error)))
}

pub(crate) fn summaries(
    store: &Store,
    relation: &TestRelation<'_>,
    queries: Vec<(String, TestQuery)>,
    batch: &mut Batch,
) -> Result<()> {
    let mut scalar = Vec::new();
    for (id, query) in queries {
        if matches!(query, TestQuery::Repeated { .. } | TestQuery::NotOne) {
            let counted = compile_query(store, relation, &query, true, Some(&batch.previous))?;
            batch.add_job(job(
                store,
                relation,
                counted,
                vec![CounterSource::Violations { checks: vec![id] }],
            )?);
        } else {
            scalar.push((id, query));
        }
    }
    let mut cells = cells_for(store)?;
    let (mut rows, mut untrusted) = test_rows(&mut cells, relation)?;
    let population = match rows.population(relation) {
        Ok(p) => p,
        Err(crate::CoreError::UnavailableReference(_)) if scalar.is_empty() => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut summary = Summary::default();
    equations::append(store, relation, batch, &mut rows, &mut summary)?;
    let mut values = Projection::default();
    let mut predicates = Vec::new();
    let mut sources = Vec::new();
    let mut violation = |id: String, p: Predicate| {
        if let Some(i) = predicates.iter().position(|v| v == &p) {
            if let CounterSource::Violations { checks } = &mut sources[i] {
                checks.push(id);
                return;
            }
        }
        predicates.push(p);
        sources.push(CounterSource::Violations { checks: vec![id] });
    };
    for (id, query) in scalar {
        if let TestQuery::Fact(check) = query {
            let mut aliases = BTreeMap::new();
            for column in check.checked_columns() {
                let raw = rows.column_value(column)?;
                let alias = values.add(rows.cells, population, column, raw)?;
                aliases.insert(column.clone(), alias);
            }
            violation(id, Predicate::Fact(check, aliases));
            continue;
        }
        let column = match &query {
            TestQuery::NullKey { column }
            | TestQuery::Null { column }
            | TestQuery::OutsideType { column, .. }
            | TestQuery::OutsideGraph { column, .. } => column,
            _ => unreachable!(),
        };
        let value = rows.column_value(column)?;
        let name = values.add(rows.cells, population, column, value)?;
        let p = match query {
            TestQuery::NullKey { .. } => Predicate::NullKey(name),
            TestQuery::Null { .. } => Predicate::Null(name),
            TestQuery::OutsideGraph { vertices, .. } => Predicate::OutsideGraph(name, vertices),
            TestQuery::OutsideType { declared, .. } => {
                let test = membership(rows.cells, value, &declared)?;
                Predicate::Outside(name, values.add(rows.cells, population, CHECK, test)?)
            }
            _ => unreachable!(),
        };
        violation(id, p);
    }
    untrusted.null_keys = false;
    untrusted.scope = scope::PhysicalScope::plan(&batch.previous, relation, None)?;
    let population_checks =
        equations::population_prerequisites(relation, batch, &rows, population, &summary)?;
    let mut unavailable = std::collections::BTreeSet::new();
    for (mut check, predicate, output) in summary.checks {
        check.evidence = counterexample_evidence(counterexamples(
            &mut rows, population, relation, &untrusted, predicate, output,
        ))?;
        if matches!(&check.evidence, Evidence::Sql { .. }) {
            violation(
                check.id.clone(),
                Predicate::Flag(values.add(rows.cells, population, CHECK, predicate)?),
            );
        } else {
            unavailable.insert(check.id.clone());
        }
        batch.add_check(check);
    }
    if sources.is_empty() {
        return Ok(());
    }
    untrusted.null_keys = true;
    let key = if let Some(column) = relation.scalar_key() {
        let value = rows.column_value(column)?;
        Some(values.add(rows.cells, population, column, value)?)
    } else {
        None
    };
    let r = relation.representation;
    if population == rows.read {
        let (database, table) = r
            .storage
            .table()
            .ok_or("physical summary requires a table")?;
        if let Some(source) = batch.full_count(database, table)? {
            predicates.push(Predicate::All);
            sources.push(source);
        }
    }
    if !r.optional {
        if let Some(prerequisites) =
            population_checks.filter(|ids| ids.iter().all(|id| !unavailable.contains(id)))
        {
            if let Some(domain) = store.cell_dimension_domain(&r.domain.cell(store)?)? {
                let population = domain.key()?.to_string();
                predicates.push(Predicate::Facts);
                sources.push(CounterSource::Observation {
                    key: ObservationKey::Logical {
                        population: population.clone(),
                    },
                    fingerprint: population,
                    prerequisites,
                    origin: Origin::Summary,
                });
            }
        }
        for (source, predicate) in summary.observations {
            // No predicate is projected solely to obtain a size if its
            // supporting equation failed to produce a check.
            if let CounterSource::Observation { prerequisites, .. } = &source {
                if prerequisites.iter().any(|id| unavailable.contains(id)) {
                    continue;
                }
            }
            predicates.push(Predicate::Flag(
                values.add(rows.cells, population, CHECK, predicate)?,
            ));
            sources.push(source);
        }
    }
    let compiled = compile_test(
        store,
        &cells.local,
        &population,
        &values.columns,
        &untrusted,
        |wrap, facts, shown| {
            let mut projection = vec![];
            let mut columns = vec![];
            for (i, p) in predicates.iter().enumerate() {
                if untrusted.scope.is_some()
                    && matches!(sources[i], CounterSource::Observation { .. })
                {
                    continue;
                }
                let name = format!("C{i}");
                projection
                    .push(count_if(p.conditions(store, shown, key.as_deref())?).aliased(&name));
                columns.push(counter_column(&name));
            }
            let mut select = Select::new(projection);
            select.from = Some(From::aliased(wrap.cte(facts, "checked"), "f"));
            Ok((select.query(), columns))
        },
    )?;
    // Keep the address of the full job while removing every measurement
    // from a summary whose input was restricted to changed rows.
    let mut summary = job(store, relation, compiled, sources)?;
    if untrusted.scope.is_some() {
        summary
            .columns
            .retain(|c| matches!(c.source, CounterSource::Violations { .. }));
    }
    batch.add_summary(relation.binding, summary);
    Ok(())
}
