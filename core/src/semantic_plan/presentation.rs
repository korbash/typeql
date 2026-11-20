//! One-way presentation of immutable owned plans to the existing Rust SQL
//! compiler. Local expression/plan ids never leave this closed graph and never
//! become model identity, saved formulas or mutable binding state.
use super::{
    values::{Completed, ExpressionPlan, Source, Value},
    Expr, Lookup, Type,
};
use crate::formula::ExpressionKind;
use crate::{
    formula::{Expressions, FormulaSource},
    model,
    storage::{
        cell_operation::{FieldKind, Member, Operation},
        CellFormula, CellId, CellInput,
    },
};
use std::collections::{BTreeMap, BTreeSet};
mod bindings;
type Result<T> = std::result::Result<T, crate::CoreError>;
/// Display is a projection of the exact population. No projection column is
/// added to its row identity, and nullable values never become row predicates.
pub(crate) fn dimension(
    store: &crate::storage::Store,
    cell: &CellId,
    columns: Vec<(String, CellId)>,
) -> Result<crate::sql::Graph> {
    let mut evaluator = crate::module_graph::cell_evaluator()?;
    let mut temporary = BTreeMap::new();
    let mut selected = Vec::new();
    for (name, metric) in columns {
        let formula = CellFormula {
            operation: Operation::Member(Member::default()),
            inputs: vec![CellInput::Cell(cell.clone()), CellInput::Cell(metric)],
        };
        let value = evaluator.evaluate(&formula, |id| {
            Ok((
                store
                    .cell_formula(id)?
                    .ok_or("missing display metric formula")?,
                store.cell_result_required(id)?,
            ))
        })?;
        if let Value::Error(cause) = &value.value {
            return Err(cause.clone().into());
        }
        let id = formula.id()?;
        temporary.insert(id.clone(), (formula, value));
        selected.push((name, id));
    }
    let mut view = View {
        fetch: &mut |id: &CellId| -> Result<(CellFormula, Completed)> {
            if let Some(value) = temporary.get(id) {
                return Ok(value.clone());
            }
            Ok((
                store.cell_formula(id)?.ok_or("missing SQL input formula")?,
                store.cell_result_required(id)?,
            ))
        },
        physical: store,
        physical_columns: BTreeMap::new(),
        active_bindings: BTreeSet::new(),
        expressions: Expressions::standalone(),
        plans: vec![],
        nominal_plans: BTreeMap::new(),
        cells: BTreeMap::new(),
        active: BTreeSet::new(),
        pullbacks: vec![],
    };
    let (formula, value) = view.load(cell)?;
    let source = match value.value {
        Value::Set {
            source: Some(source),
            ..
        } => view.source(cell, &formula, &source)?,
        Value::Set {
            plan: super::values::SetPlan::Static(domain),
            ..
        } => view.source(cell, &formula, &Source::Nominal { domain })?,
        Value::Error(cause) => return Err(cause.into()),
        _ => return Err("SQL display requires a dimension".into()),
    };
    let mut entries = selected
        .into_iter()
        .map(|(name, cell)| {
            Ok(crate::sql::Entry {
                name,
                expression: view.cell(&cell)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let grouping = match value.r#type {
        super::values::StaticType::Set(domain @ Type::Cube(_)) => {
            let Type::Cube(schema) = &domain else {
                unreachable!()
            };
            Some(view.cube_transport(cell, &domain, schema, &mut entries)?)
        }
        _ => None,
    };
    Ok(crate::sql::Graph {
        version: 1,
        expressions: view.expressions,
        plans: view.plans,
        entries,
        source,
        row_plan: None,
        export_grouping: false,
        grouping,
        dialect: "snowflake".into(),
    })
}
fn identity_operation(operation: &Operation) -> bool {
    matches!(
        operation,
        Operation::SourceField {
            kind: FieldKind::Identity | FieldKind::IdentityRepresentation,
            ..
        }
    )
}

/// A transient lowering substitution, never a stored cell or type decision.
#[derive(Clone, Copy)]
enum PairView {
    Element(usize),
    Tuple,
}
struct Pullback {
    from: super::values::ResolvedSourceKey,
    parent: usize,
    source: model::Source,
    row: bool,
}
struct View<'a> {
    physical: &'a crate::storage::Store,
    physical_columns: BTreeMap<(String, CellId), (usize, String)>,
    active_bindings: BTreeSet<String>,
    pullbacks: Vec<Pullback>,
    fetch: &'a mut dyn FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    expressions: Expressions,
    plans: Vec<model::Plan>,
    nominal_plans: BTreeMap<String, usize>,
    cells: BTreeMap<CellId, usize>,
    active: BTreeSet<CellId>,
}
impl View<'_> {
    fn load(&mut self, id: &CellId) -> Result<(CellFormula, Completed)> {
        let (formula, value) = (self.fetch)(id)?;
        value.validate_inputs(&formula)?;
        Ok((formula, value))
    }
    fn resolve_source(&mut self, source: &Source, formula: &CellFormula) -> Result<Source> {
        super::values::resolve_source(source, formula, &mut self.fetch)
    }
    fn checked(formula: &CellFormula, id: &CellId) -> Result<()> {
        if formula
            .inputs
            .iter()
            .any(|input| matches!(input,CellInput::Cell(input) if input==id))
        {
            Ok(())
        } else {
            Err("presentation reference outside formula inputs".into())
        }
    }
    fn cell(&mut self, id: &CellId) -> Result<usize> {
        {
            let (formula, value) = self.load(id)?;
            if let (super::values::StaticType::Metric(dtype), Value::Metric(metric)) =
                (value.r#type, value.value)
            {
                let key = self.source_key(&metric.source, &formula)?;
                let declared_field = match &formula.operation {
                    Operation::SourceField { key, .. } => Some(&key.name),
                    _ => None,
                };
                if declared_field.is_some() && !self.nominal_plans.contains_key(&key) {
                    self.source(id, &formula, &metric.source)?;
                }
                if let Some((plan, name)) = self.physical_columns.get(&(key, id.clone())).cloned() {
                    return self.physical_reference(
                        &dtype.domain,
                        plan,
                        name,
                        identity_operation(&formula.operation),
                    );
                }
                if let Some(column) = declared_field {
                    return Err(format!(
                        "metric {column} has no explicitly selected physical binding"
                    )
                    .into());
                }
            }
        }
        if let Some(result) = self.cells.get(id).filter(|_| self.pullbacks.is_empty()) {
            return Ok(*result);
        }
        if !self.active.insert(id.clone()) {
            return Err("cycle in owned expression inputs".into());
        }
        let (formula, value) = self.load(id)?;
        let tagged_axis = matches!(formula.operation, Operation::CubeAxis(_))
            && matches!(&value.r#type, super::values::StaticType::Metric(dtype) if bindings::has_nominal(&dtype.result));
        let expression = match value.value {
            Value::Metric(plan)
                if matches!(plan.source, Source::Cube { .. })
                    && matches!(&plan.expression, Expr::Node(node) if matches!(node.as_ref(), crate::formula::Expression { kind: ExpressionKind::Aggregate {..}, .. })) =>
            {
                let result = self.cube_metric(id, &formula, &plan.source, plan.expression)?;
                self.active.remove(id);
                if self.pullbacks.is_empty() {
                    self.cells.insert(id.clone(), result);
                }
                return Ok(result);
            }
            Value::Metric(plan) => {
                let mut expression = plan.expression;
                if tagged_axis {
                    if let Expr::Node(node) = &mut expression {
                        if let ExpressionKind::CubeAxis {
                            projection: model::CubeProjection::Value { keyed, .. },
                            ..
                        } = &mut node.kind
                        {
                            *keyed = true;
                        }
                    }
                }
                expression
            }
            Value::Literal { expression } => expression,
            Value::Set {
                source: Some(source),
                ..
            } => Expr::Node(Box::new(crate::formula::Expression {
                meta: Default::default(),
                kind: ExpressionKind::Field {
                    plan: source,
                    name: crate::model::FACT_IDENTITY.into(),
                },
            })),
            Value::Set {
                plan: super::values::SetPlan::Static(domain),
                source: None,
            } => Expr::Node(Box::new(crate::formula::Expression {
                meta: Default::default(),
                kind: ExpressionKind::Field {
                    plan: Source::Nominal { domain },
                    name: crate::model::FACT_IDENTITY.into(),
                },
            })),
            Value::Error(cause) => return Err(cause.into()),
            _ => return Err("expression input is not a metric or literal".into()),
        };
        let result = self.expression(id, &formula, expression)?;
        self.active.remove(id);
        if self.pullbacks.is_empty() {
            self.cells.insert(id.clone(), result);
        }
        Ok(result)
    }
    fn expression(
        &mut self,
        owner: &CellId,
        formula: &CellFormula,
        expression: ExpressionPlan,
    ) -> Result<usize> {
        match expression {
            Expr::Input(id) => {
                Self::checked(formula, &id)?;
                self.cell(&id)
            }
            Expr::PairElement { input, index } => {
                Self::checked(formula, &input)?;
                self.pair_cell(&input, PairView::Element(index))
            }
            Expr::Apply { function, receiver } => {
                Self::checked(formula, &function)?;
                Self::checked(formula, &receiver)?;
                self.apply(&function, &receiver)
            }
            Expr::Lookup {
                function,
                receiver,
                lookup,
            } => {
                Self::checked(formula, &function)?;
                Self::checked(formula, &receiver)?;
                self.lookup(&function, &receiver, lookup)
            }
            Expr::Node(mut node) => {
                // Field names are used by type inference. SQL projects the same
                // tuple positions without lowering the metadata as extra columns.
                node.meta_mut().named_fields = None;
                let population = match node.as_mut() {
                    crate::formula::Expression {
                        meta,
                        kind: ExpressionKind::Window { .. },
                    } => meta.source_type.take(),
                    crate::formula::Expression {
                        kind: ExpressionKind::Top { input_source, .. },
                        ..
                    } => input_source.take(),
                    _ => None,
                };
                if let Some(population) = population {
                    return self.window(owner, formula, population, node);
                }
                if let crate::formula::Expression {
                    kind:
                        ExpressionKind::Call {
                            name, arguments, ..
                        },
                    ..
                } = node.as_ref()
                {
                    if (name.starts_with("tuple_left_") || name.starts_with("tuple_right_"))
                        && arguments.len() == 1
                    {
                        if let Expr::Input(input) = &arguments[0] {
                            Self::checked(formula, input)?;
                            if matches!(self.load(input)?.1.value,Value::Metric(plan) if matches!(plan.shape, crate::model::MetricShape::Pair { .. }))
                            {
                                let tuple = self.pair_cell(input, PairView::Tuple)?;
                                return self.allocate(crate::formula::Expression {
                                    meta: Default::default(),
                                    kind: ExpressionKind::Call {
                                        name: name.clone(),
                                        arguments: vec![tuple],
                                    },
                                });
                            }
                        }
                    }
                }
                if let crate::formula::Expression {
                    kind: ExpressionKind::Field { plan, name, .. },
                    ..
                } = node.as_ref()
                {
                    let key = self.resolved_source_key(plan, formula)?;
                    if let Some((parent, source, row)) = self
                        .pullbacks
                        .iter()
                        .rev()
                        .find(|p| p.from == key)
                        .map(|p| (p.parent, p.source.clone(), p.row))
                    {
                        if identity_operation(&formula.operation)
                            || name == crate::model::FACT_IDENTITY
                        {
                            return Ok(parent);
                        }
                        let value = if row {
                            crate::formula::Expression {
                                meta: Default::default(),
                                kind: ExpressionKind::Field {
                                    plan: source
                                        .plan()
                                        .ok_or("row pullback needs a plan source")?,
                                    name: name.clone(),
                                },
                            }
                        } else {
                            let target = self.source(owner, formula, plan)?;
                            let name = {
                                let (_, value) = self.load(owner)?;
                                if let Value::Metric(metric) = value.value {
                                    let key = self.source_key(&metric.source, formula)?;
                                    self.physical_columns
                                        .get(&(key, owner.clone()))
                                        .map(|(_, column)| column.clone())
                                        .unwrap_or_else(|| name.clone())
                                } else {
                                    name.clone()
                                }
                            };
                            crate::formula::Expression {
                                meta: crate::formula::Metadata {
                                    target_plan: target.plan(),
                                    source_type: Some(FormulaSource::Data(Box::new(target))),
                                    ..Default::default()
                                },
                                kind: ExpressionKind::Property { parent, name },
                            }
                        };
                        return self.allocate(value);
                    }
                    if name == crate::model::FACT_IDENTITY {
                        let source = self.source(owner, formula, plan)?;
                        if source.tag == model::SourceKind::Unit {
                            return self.unit_value();
                        }
                        let mut population = &source;
                        while population.tag == model::SourceKind::Filter {
                            population = population
                                .input
                                .as_deref()
                                .ok_or("filter source lost its input")?;
                        }
                        if population.tag == model::SourceKind::Group {
                            return self.group_identity(&population.dimensions);
                        }
                    }
                }
                // Convert the three typed reference families separately so the
                // mapper never has aliases to mutable view state. No JSON walk.
                let mut expressions = Vec::new();
                let mut plans = Vec::new();
                let mut sources = Vec::new();
                node.visit_refs(
                    &mut |value| {
                        let independent = match node.as_ref() {
                            crate::formula::Expression {
                                kind: ExpressionKind::Aggregate { .. },
                                ..
                            } => true,
                            crate::formula::Expression {
                                kind: ExpressionKind::InQuery { candidate, .. },
                                ..
                            } => std::ptr::eq(value, candidate),
                            crate::formula::Expression {
                                kind:
                                    ExpressionKind::MetricRelation {
                                        key, value: metric, ..
                                    },
                                ..
                            } => std::ptr::eq(value, key) || std::ptr::eq(value, metric),
                            _ => false,
                        };
                        expressions.push((value.clone(), independent));
                        Ok(())
                    },
                    &mut |value| {
                        plans.push(value.clone());
                        Ok(())
                    },
                    &mut |value| {
                        sources.push(value.clone());
                        Ok(())
                    },
                )?;
                let mut expressions = expressions
                    .into_iter()
                    .map(|(value, independent)| {
                        if independent {
                            self.independent(|view| view.expression(owner, formula, value))
                        } else {
                            self.expression(owner, formula, value)
                        }
                    })
                    .collect::<Result<Vec<_>>>()?
                    .into_iter();
                let mut plans = plans
                    .into_iter()
                    .map(|value| {
                        self.source(owner, formula, &value)?.plan().ok_or_else(|| {
                            crate::CoreError::Invalid("expression plan is a unit source".into())
                        })
                    })
                    .collect::<Result<Vec<_>>>()?
                    .into_iter();
                let mut sources = sources
                    .into_iter()
                    .map(|value| {
                        Ok(FormulaSource::Data(Box::new(
                            self.source(owner, formula, &value)?,
                        )))
                    })
                    .collect::<Result<Vec<_>>>()?
                    .into_iter();
                let mut node = node.try_map_refs(
                    &mut |_| Ok(expressions.next().expect("typed expression visitor order")),
                    &mut |_| Ok(plans.next().expect("typed plan visitor order")),
                    &mut |_| Ok(sources.next().expect("typed source visitor order")),
                )?;
                // Pre-group source filters and nullable key checks lower to the
                // SQL compiler's existing aggregate predicate slot.
                if let crate::formula::Expression {
                    meta,
                    kind:
                        ExpressionKind::Aggregate {
                            metric_source: Some(FormulaSource::Data(source)),
                            ..
                        },
                } = &mut node
                {
                    if let Some(predicate) = source.dimension_filter {
                        meta.dimension_filter = Some(match meta.dimension_filter {
                            None => predicate,
                            Some(previous) => {
                                let condition = crate::formula::Expression {
                                    meta: Default::default(),
                                    kind: ExpressionKind::Boolean {
                                        operator: crate::formula::Operator::And,
                                        left: previous,
                                        right: predicate,
                                    },
                                };
                                self.expressions.add(condition)?
                            }
                        });
                    }
                }
                self.allocate(node)
            }
        }
    }
    fn allocate(&mut self, node: crate::formula::Expression) -> Result<usize> {
        self.expressions.add(node)
    }
    /// Query populations bind their own inputs. Only an application's receiver
    /// is substituted; candidate rows and aggregate/key/value sources stay local.
    fn independent<T>(&mut self, lower: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let outer = std::mem::take(&mut self.pullbacks);
        let result = lower(self);
        self.pullbacks = outer;
        result
    }
    fn resolved_source_key(
        &mut self,
        source: &Source,
        formula: &CellFormula,
    ) -> Result<super::values::ResolvedSourceKey> {
        self.resolve_source(source, formula)?.comparison_key()
    }
    fn apply(&mut self, function: &CellId, receiver: &CellId) -> Result<usize> {
        self.apply_component(function, receiver, None)
    }
    fn window(
        &mut self,
        owner: &CellId,
        formula: &CellFormula,
        population: Source,
        window: Box<crate::formula::Expression<ExpressionPlan, Source, Source>>,
    ) -> Result<usize> {
        use crate::formula::{Expression, Metadata};
        let source = self.source(owner, formula, &population)?;
        let identity = Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Field {
                plan: population,
                name: crate::model::FACT_IDENTITY.into(),
            },
        }));
        // Compute the window on its own population, then use fact identity to
        // carry its value through filters, aggregate consumers and composition.
        let parent = self.expression(owner, formula, identity.clone())?;
        let (key, value, source) = self.independent(|view| {
            let key = view.expression(owner, formula, identity)?;
            if let Expression { kind: ExpressionKind::Top { value, by, other, limit, .. }, .. } = *window {
                let category = view.expression(owner, formula, value)?;
                let score = view.expression(owner, formula, by)?;
                let fallback = view.expression(owner, formula, other)?;
                let (_, value) = view.load(owner)?;
                let tagged = matches!(value.r#type,
                    super::values::StaticType::Metric(dtype) if bindings::has_nominal(&dtype.result));
                view.rank_categories(source, key, category, score, fallback, limit, tagged)
            } else {
                let value = view.expression(owner, formula, Expr::Node(window))?;
                Ok((key, value, source))
            }
        })?;
        self.allocate(Expression {
            meta: Metadata {
                name: Some("window".into()),
                ..Default::default()
            },
            kind: ExpressionKind::MetricRelation {
                parent,
                key,
                value,
                value_source: FormulaSource::Data(Box::new(source)),
            },
        })
    }
    fn rank_categories(
        &mut self,
        population: model::Source,
        identity: usize,
        category: usize,
        score: usize,
        fallback: usize,
        limit: u64,
        tagged: bool,
    ) -> Result<(usize, usize, model::Source)> {
        use crate::formula::Expression;
        // Evaluate each operand at the receiver grain before grouping its
        // category. This also preserves filters and already grouped inputs.
        let id = self.plan(
            model::PlanKind::Result,
            Some(population),
            None,
            None,
            identity,
        )?;
        let mut columns = vec![
            ("category", category),
            ("score", score),
            ("fallback", fallback),
        ];
        if tagged {
            columns.push(("category_key", self.exact_key(category)?));
            columns.push(("fallback_key", self.exact_key(fallback)?));
        }
        let plan = &mut self.plans[id - 1];
        plan.name = "RankedRows".into();
        for (name, expression) in columns {
            plan.schema.push(model::Column {
                name: name.into(),
                kind: "variant".into(),
                nullable: true,
                expression: Some(expression),
                ..Default::default()
            });
        }
        let mut column = |name: &str| {
            self.allocate(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Field {
                    plan: id,
                    name: name.into(),
                },
            })
        };
        let key = column("value")?;
        let value = column("category")?;
        let by = column("score")?;
        let other = column("fallback")?;
        let (value, other) = if tagged {
            let category_key = column("category_key")?;
            let fallback_key = column("fallback_key")?;
            (
                self.keyed_value(value, category_key)?,
                self.keyed_value(other, fallback_key)?,
            )
        } else {
            (value, other)
        };
        let source = model::Source {
            tag: model::SourceKind::Plan,
            id: Some(id),
            ..Default::default()
        };
        let value = self.allocate(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Top {
                value,
                by,
                other,
                limit,
                input_source: Some(FormulaSource::Data(Box::new(source.clone()))),
            },
        })?;
        Ok((key, value, source))
    }
    fn lookup(&mut self, function: &CellId, receiver: &CellId, lookup: Lookup) -> Result<usize> {
        use crate::formula::{Expression, Metadata};
        let parent = self.cell(receiver)?;
        self.independent(|view| {
            let (formula, completed) = view.load(function)?;
            let Value::Metric(plan) = completed.value else {
                return Err("lookup input is not a metric".into());
            };
            let source = view.source(function, &formula, &plan.source)?;
            let (key, value, asof, name) = match lookup {
                Lookup::Asof { next } => (
                    *source
                        .dimensions
                        .first()
                        .ok_or("asof lost its grouping key")?,
                    view.cell(function)?,
                    Some(if next { "next" } else { "none" }.into()),
                    "asof",
                ),
                Lookup::Inverse => {
                    let key = view.cell(function)?;
                    let value = view.expression(
                        function,
                        &formula,
                        Expr::Node(Box::new(Expression {
                            meta: Metadata::default(),
                            kind: ExpressionKind::Field {
                                plan: plan.source,
                                name: crate::model::FACT_IDENTITY.into(),
                            },
                        })),
                    )?;
                    (key, value, None, "inverse")
                }
            };
            view.allocate(Expression {
                meta: Metadata {
                    asof,
                    name: Some(name.into()),
                    ..Default::default()
                },
                kind: ExpressionKind::MetricRelation {
                    parent,
                    key,
                    value,
                    value_source: FormulaSource::Data(Box::new(source)),
                },
            })
        })
    }
    fn unit_value(&mut self) -> Result<usize> {
        self.allocate(crate::formula::Expression {
            meta: Default::default(),
            kind: ExpressionKind::Literal {
                value: "unit".into(),
            },
        })
    }
    fn function_component(
        &mut self,
        function: &CellId,
        component: Option<PairView>,
    ) -> Result<usize> {
        match component {
            Some(view) => self.pair_cell(function, view),
            None => self.cell(function),
        }
    }
    fn pair_cell(&mut self, cell: &CellId, view: PairView) -> Result<usize> {
        let (formula, value) = self.load(cell)?;
        match value.value {
            Value::Metric(plan) => self.pair_expression(cell, &formula, plan.expression, view),
            Value::Error(cause) => Err(cause.into()),
            _ => Err("pair component requires a metric".into()),
        }
    }
    fn pair_expression(
        &mut self,
        owner: &CellId,
        formula: &CellFormula,
        expression: ExpressionPlan,
        view: PairView,
    ) -> Result<usize> {
        use crate::formula::Expression as E;
        match expression {
            Expr::Input(input) => {
                Self::checked(formula, &input)?;
                self.pair_cell(&input, view)
            }
            Expr::Apply { function, receiver } => {
                Self::checked(formula, &function)?;
                Self::checked(formula, &receiver)?;
                self.apply_component(&function, &receiver, Some(view))
            }
            Expr::Node(node) => match *node {
                E {
                    kind: ExpressionKind::Pair { values, .. },
                    ..
                } => match view {
                    PairView::Element(index) => self.expression(
                        owner,
                        formula,
                        values
                            .into_iter()
                            .nth(index)
                            .ok_or("pair component is out of bounds")?,
                    ),
                    PairView::Tuple => {
                        let mut values = values.into_iter();
                        let mut tuple = self.expression(
                            owner,
                            formula,
                            values.next().ok_or("pair has no components")?,
                        )?;
                        for value in values {
                            let right = self.expression(owner, formula, value)?;
                            tuple = self.allocate(E {
                                meta: Default::default(),
                                kind: ExpressionKind::Call {
                                    name: "tuple".into(),
                                    arguments: vec![tuple, right],
                                },
                            })?;
                        }
                        Ok(tuple)
                    }
                },
                E {
                    kind:
                        ExpressionKind::Case {
                            branches, default, ..
                        },
                    ..
                } => {
                    let branches = branches
                        .into_iter()
                        .map(|branch| {
                            Ok(crate::formula::Branch {
                                when: self.expression(owner, formula, branch.when)?,
                                then_value: self.pair_expression(
                                    owner,
                                    formula,
                                    branch.then_value,
                                    view,
                                )?,
                            })
                        })
                        .collect::<Result<Vec<_>>>()?;
                    let default = self.pair_expression(owner, formula, default, view)?;
                    self.allocate(E {
                        meta: Default::default(),
                        kind: ExpressionKind::Case { branches, default },
                    })
                }
                E {
                    kind: ExpressionKind::Null { .. },
                    ..
                } => self.allocate(E {
                    meta: Default::default(),
                    kind: ExpressionKind::Null {},
                }),
                _ => Err("pair needs owned components".into()),
            },
            _ => Err("pair needs owned components".into()),
        }
    }
    fn apply_component(
        &mut self,
        function: &CellId,
        receiver: &CellId,
        component: Option<PairView>,
    ) -> Result<usize> {
        let (function_formula, function_value) = self.load(function)?;
        let (receiver_formula, receiver_value) = self.load(receiver)?;
        let function_source = match function_value.value {
            Value::Metric(plan) => plan.source,
            Value::Error(cause) => return Err(cause.into()),
            _ => return Err("application input is not a function".into()),
        };
        let (receiver_source, mut row) = match receiver_value.value {
            Value::Metric(plan) => (plan.source, false),
            Value::Set {
                source: Some(source),
                ..
            } => (source, true),
            Value::Set {
                plan: super::values::SetPlan::Static(domain),
                source: None,
            } => (Source::Nominal { domain }, true),
            Value::Literal { .. } => (Source::Unit, false),
            Value::Error(cause) => return Err(cause.into()),
            _ => return Err("application receiver has no logical source".into()),
        };
        let from = self.resolve_source(&function_source, &function_formula)?;
        let from_key = from.comparison_key()?;
        let receiver_key = self.resolved_source_key(&receiver_source, &receiver_formula)?;
        if row && component.is_none() {
            let resolved = self.resolve_source(&receiver_source, &receiver_formula)?;
            let mut base = &resolved;
            while let Source::Filter { input, .. } = base {
                base = input;
            }
            if let Source::Nominal { domain } = base {
                // An inherited declaration may be implemented on an exact
                // narrower target. Its binding cannot replace the wider
                // function globally in another part of this same request.
                let _ = self.source(receiver, &receiver_formula, &receiver_source)?;
                let key = self.source_key(&receiver_source, &receiver_formula)?;
                if let Some((plan, name)) =
                    self.physical_columns.get(&(key, function.clone())).cloned()
                {
                    return self.physical_reference(
                        domain,
                        plan,
                        name,
                        identity_operation(&function_formula.operation),
                    );
                }
            }
        }
        // An identity dimension application retains the function's exact source.
        if row {
            if from_key == receiver_key {
                return self.function_component(function, component);
            }
            if matches!(from, Source::Group { .. }) {
                let population = self.resolve_source(&receiver_source, &receiver_formula)?;
                let mut input = &population;
                while let Source::Filter {
                    input: filtered, ..
                } = input
                {
                    input = filtered;
                }
                // A post-group predicate narrows the rows on which the
                // measure is read. It does not change its grouping inputs.
                if input.comparison_key()? == from_key {
                    return self.function_component(function, component);
                }
            }
        }
        // Union/product rows carry fact identities, not a branch's storage
        // columns. An explicit application into a branch is a key lookup;
        // flattening it onto the union row would read nonexistent columns.
        if row {
            let population = self.resolve_source(&receiver_source, &receiver_formula)?;
            let mut receiver_base = &population;
            while let Source::Filter { input, .. } = receiver_base {
                receiver_base = input;
            }
            let mut function_base = &from;
            while let Source::Filter { input, .. } = function_base {
                function_base = input;
            }
            let separate_nominal = matches!((function_base,receiver_base),(Source::Nominal{domain:a},Source::Nominal{domain:b}) if a.hash()?!=b.hash()?);
            if matches!(receiver_base, Source::Union(_) | Source::Product { .. })
                || separate_nominal
            {
                row = false;
            }
        }
        let mut parent = self.cell(receiver)?;
        let mut source = self.source(receiver, &receiver_formula, &receiver_source)?;
        if row {
            let receiver_population = self.resolve_source(&receiver_source, &receiver_formula)?;
            let mut underlying_receiver = &receiver_population;
            while let Source::Filter { input, .. } = underlying_receiver {
                underlying_receiver = input;
            }
            let underlying_receiver_key = underlying_receiver.comparison_key()?;
            if let Some(outer) =
                self.pullbacks.iter().rev().find(|outer| {
                    outer.from == receiver_key || outer.from == underlying_receiver_key
                })
            {
                // The formal dimension may already denote an outer scalar or
                // rebased row. Continue that substitution instead of restoring it.
                parent = outer.parent;
                row = outer.row;
                source = outer.source.clone();
            }
        }
        // Group application is an exact lookup by its existing logical keys.
        // The group input and its pre-group filters remain untouched.
        let mut underlying = &from;
        while let Source::Filter { input, .. } = underlying {
            underlying = input;
        }
        if matches!(underlying, Source::Cube { .. } | Source::CubeLevel { .. }) {
            let target = self.source(function, &function_formula, &function_source)?;
            let key = self.allocate(crate::formula::Expression {
                meta: Default::default(),
                kind: ExpressionKind::Field {
                    plan: target.plan().ok_or("group level has no population")?,
                    name: crate::model::FACT_IDENTITY.into(),
                },
            })?;
            let value = self.independent(|view| view.function_component(function, component))?;
            return self.allocate(crate::formula::Expression {
                meta: Default::default(),
                kind: ExpressionKind::MetricRelation {
                    parent,
                    key,
                    value,
                    value_source: FormulaSource::Data(Box::new(target)),
                },
            });
        }
        if matches!(underlying, Source::Group { .. }) {
            let target = self.source(function, &function_formula, &function_source)?;
            let mut grouped = &target;
            while grouped.tag == model::SourceKind::Filter {
                grouped = grouped
                    .input
                    .as_deref()
                    .ok_or("filter source lost its input")?;
            }
            let key = self.group_identity(&grouped.dimensions)?;
            let value = self.independent(|view| view.function_component(function, component))?;
            return self.allocate(crate::formula::Expression {
                meta: Default::default(),
                kind: ExpressionKind::MetricRelation {
                    parent,
                    key,
                    value,
                    value_source: FormulaSource::Data(Box::new(target)),
                },
            });
        }
        self.pullbacks.push(Pullback {
            from: underlying.comparison_key()?,
            parent,
            source,
            row,
        });
        let result = self.function_component(function, component);
        self.pullbacks.pop();
        result
    }
    fn group_identity(&mut self, keys: &[usize]) -> Result<usize> {
        let Some((&first, rest)) = keys.split_first() else {
            return self.unit_value();
        };
        // Keep the same left-associated product as the declared group type.
        rest.iter().try_fold(first, |left, &right| {
            self.allocate(crate::formula::Expression {
                meta: Default::default(),
                kind: ExpressionKind::Call {
                    name: "tuple".into(),
                    arguments: vec![left, right],
                },
            })
        })
    }
    fn source_key(&mut self, source: &Source, formula: &CellFormula) -> Result<String> {
        use sha2::{Digest, Sha256};
        let resolved = self.resolve_source(source, formula)?;
        Ok(format!(
            "owned:{:x}",
            Sha256::digest(crate::storage::canonical_key(&resolved)?)
        ))
    }
    fn plan(
        &mut self,
        tag: model::PlanKind,
        result_source: Option<model::Source>,
        left: Option<usize>,
        right: Option<usize>,
        identity: usize,
    ) -> Result<usize> {
        let mut plan = model::Plan {
            id: 0,
            tag,
            name: "Product".into(),
            identity: Some("value".into()),
            schema: vec![model::Column {
                name: "value".into(),
                kind: "variant".into(),
                nullable: false,
                unique: true,
                physical: None,
                expression: Some(identity),
                formula: Some(identity),
                unused: false,
                value_type: None,
                type_key: None,
                description: None,
            }],
            fact_domain: None,
            table: None,
            input: None,
            left,
            right,
            branches: vec![],
            conditions: vec![],
            rows: vec![],
            result_source,
            projections: BTreeMap::new(),
        };
        let id = self.plans.len() + 1;
        plan.id = id;
        self.plans.push(plan);
        Ok(id)
    }
    fn cube_group(
        &mut self,
        owner: &CellId,
        formula: &CellFormula,
        source: &Source,
    ) -> Result<(model::Source, usize)> {
        let Source::Cube {
            input,
            axes,
            schema,
        } = source
        else {
            unreachable!()
        };
        let input = self.source(owner, formula, input)?;
        let mut facts = vec![self.allocate(crate::formula::Expression {
            meta: Default::default(),
            kind: ExpressionKind::Literal {
                value: Type::Cube(schema.clone()).hash()?.into(),
            },
        })?];
        let mut dimensions = Vec::new();
        for (axis, (role, definition)) in axes.iter().zip(&schema.roles) {
            use crate::formula::Expression;
            let axis = self.expression(owner, formula, axis.clone())?;
            let axis = match self.expressions.get(axis) {
                Some(Expression {
                    kind: ExpressionKind::Cube { value, .. },
                    ..
                }) => *value,
                _ => axis,
            };
            let axis = if let Some(domain) = bindings::nominal_domain(&definition.dtype)? {
                let mut value = self
                    .expressions
                    .get(axis)
                    .ok_or("missing cube axis value")?
                    .clone();
                value.meta_mut().fact_domain = Some(domain);
                self.allocate(value)?
            } else {
                axis
            };
            let exact = self.exact_key(axis)?;
            // SQL must retain two independent roles even for GROUP BY (f, f).
            let role = self.allocate(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Literal {
                    value: role.clone().into(),
                },
            })?;
            let key = self.allocate(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Call {
                    name: "tuple".into(),
                    arguments: vec![role, axis, exact],
                },
            })?;
            let flag = if definition.rolled {
                dimensions.push(self.allocate(Expression {
                    meta: Default::default(),
                    kind: ExpressionKind::Cube { value: key },
                })?);
                Some(self.allocate(Expression {
                    meta: Default::default(),
                    kind: ExpressionKind::GroupingFlag { value: key },
                })?)
            } else {
                dimensions.push(key);
                None
            };
            let projection = self.tuple_element(key, 1, "any")?;
            let exact = self.tuple_element(key, 2, "any")?;
            let present = self.allocate(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Literal { value: 0.into() },
            })?;
            let included = self.allocate(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Call {
                    name: "tuple".into(),
                    arguments: vec![present, projection, exact],
                },
            })?;
            let fact = if let Some(flag) = flag {
                let omitted = self.allocate(Expression {
                    meta: Default::default(),
                    kind: ExpressionKind::Literal { value: 1.into() },
                })?;
                let absent = self.allocate(Expression {
                    meta: Default::default(),
                    kind: ExpressionKind::Call {
                        name: "tuple".into(),
                        arguments: vec![omitted],
                    },
                })?;
                let when = self.allocate(Expression {
                    meta: Default::default(),
                    kind: ExpressionKind::Compare {
                        operator: crate::formula::Operator::Equal,
                        left: flag,
                        right: omitted,
                    },
                })?;
                self.allocate(Expression {
                    meta: Default::default(),
                    kind: ExpressionKind::Case {
                        branches: vec![crate::formula::Branch {
                            when,
                            then_value: absent,
                        }],
                        default: included,
                    },
                })?
            } else {
                included
            };
            facts.push(fact);
        }
        let identity = self.allocate(crate::formula::Expression {
            meta: Default::default(),
            kind: ExpressionKind::Call {
                name: "tuple".into(),
                arguments: facts,
            },
        })?;
        Ok((
            model::Source {
                tag: model::SourceKind::Group,
                dimension_filter: input.dimension_filter,
                input: Some(Box::new(input)),
                dimensions,
                ..Default::default()
            },
            identity,
        ))
    }
    fn cube_population(
        &mut self,
        owner: &CellId,
        formula: &CellFormula,
        source: &Source,
    ) -> Result<model::Source> {
        let key = self.source_key(source, formula)?;
        let id = if let Some(id) = self.nominal_plans.get(&key) {
            *id
        } else {
            let (group, identity) = self.cube_group(owner, formula, source)?;
            let id = self.plan(model::PlanKind::Cube, Some(group), None, None, identity)?;
            let plan = &mut self.plans[id - 1];
            plan.name = "CubeRow".into();
            self.nominal_plans.insert(key.clone(), id);
            id
        };
        Ok(model::Source {
            tag: model::SourceKind::Plan,
            id: Some(id),
            key: Some(key),
            ..Default::default()
        })
    }
    fn cube_metric(
        &mut self,
        owner: &CellId,
        formula: &CellFormula,
        source: &Source,
        expression: ExpressionPlan,
    ) -> Result<usize> {
        let population = self.source(owner, formula, source)?;
        let (group, key) = self.cube_group(owner, formula, source)?;
        let parent = self.allocate(crate::formula::Expression {
            meta: Default::default(),
            kind: ExpressionKind::Field {
                plan: population.plan().ok_or("cube has no population")?,
                name: crate::model::FACT_IDENTITY.into(),
            },
        })?;
        let aggregate = self.independent(|view| view.expression(owner, formula, expression))?;
        let mut aggregate = self
            .expressions
            .get(aggregate)
            .ok_or("missing cube aggregate")?
            .clone();
        let crate::formula::Expression {
            kind: ExpressionKind::Aggregate { dimensions, .. },
            ..
        } = &mut aggregate
        else {
            return Err("expected a cube aggregate".into());
        };
        *dimensions = group.dimensions.clone();
        let value = self.allocate(aggregate)?;
        self.allocate(crate::formula::Expression {
            meta: Default::default(),
            kind: ExpressionKind::MetricRelation {
                parent,
                key,
                value,
                value_source: FormulaSource::Data(Box::new(group)),
            },
        })
    }
    fn tuple_element(&mut self, tuple: usize, index: usize, kind: &str) -> Result<usize> {
        use crate::formula::Expression;
        let index = self.allocate(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Literal {
                value: index.into(),
            },
        })?;
        self.allocate(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Call {
                name: format!("tuple_element_{kind}"),
                arguments: vec![tuple, index],
            },
        })
    }
    fn exact_key(&mut self, value: usize) -> Result<usize> {
        self.allocate(crate::formula::Expression {
            meta: Default::default(),
            kind: ExpressionKind::Call {
                name: crate::sql::EXACT_KEY.into(),
                arguments: vec![value],
            },
        })
    }
    fn keyed_value(&mut self, carrier: usize, key: usize) -> Result<usize> {
        self.allocate(crate::formula::Expression {
            meta: Default::default(),
            kind: ExpressionKind::Call {
                name: crate::sql::KEYED_VALUE.into(),
                arguments: vec![carrier, key],
            },
        })
    }
    fn cube_axis(
        &mut self,
        row: usize,
        index: usize,
        projection: model::CubeProjection,
    ) -> Result<usize> {
        self.allocate(crate::formula::Expression {
            meta: Default::default(),
            kind: ExpressionKind::CubeAxis {
                row,
                index,
                projection,
            },
        })
    }
    fn cube_transport(
        &mut self,
        cell: &CellId,
        domain: &Type,
        schema: &super::CubeSchema,
        entries: &mut Vec<crate::sql::Entry>,
    ) -> Result<serde_json::Value> {
        use crate::formula::Expression;
        let identity = self.cell(cell)?;
        let mut axes = Vec::new();
        for (index, (role, definition)) in schema.roles.iter().enumerate() {
            let key = super::aggregate::axis_column(index);
            let grouping = definition
                .rolled
                .then(|| super::aggregate::grouping_column(index));
            if entries
                .iter()
                .any(|entry| entry.name == key || grouping.as_ref() == Some(&entry.name))
            {
                return Err("visible metric conflicts with reserved cube transport column".into());
            }
            let output = if bindings::has_nominal(&definition.dtype)
                && bindings::nominal_domain(&definition.dtype)?.is_none()
            {
                model::CubeProjection::Key
            } else {
                model::CubeProjection::RawValue
            };
            let projection = self.cube_axis(identity, index, output)?;
            let expression = self.allocate(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Call {
                    name: "to_json".into(),
                    arguments: vec![projection],
                },
            })?;
            entries.push(crate::sql::Entry {
                name: key.clone(),
                expression,
            });
            if let Some(name) = &grouping {
                let expression =
                    self.cube_axis(identity, index, model::CubeProjection::Grouping)?;
                entries.push(crate::sql::Entry {
                    name: name.clone(),
                    expression,
                });
            }
            axes.push(serde_json::json!({"role":role,"key":key,"grouping":grouping}));
        }
        Ok(serde_json::json!({"branches":[],"cube":{"schema":domain.hash()?,"axes":axes}}))
    }
    fn cube_level(
        &mut self,
        source: &Source,
        formula: &CellFormula,
        metric: &CellId,
        present: &BTreeSet<String>,
    ) -> Result<model::Source> {
        use crate::formula::{Expression, Operator};
        let key = self.source_key(source, formula)?;
        let id = if let Some(id) = self.nominal_plans.get(&key) {
            *id
        } else {
            Self::checked(formula, metric)?;
            let (formula, value) = self.load(metric)?;
            let super::values::StaticType::Metric(dtype) = value.r#type else {
                return Err("cube level requires a metric".into());
            };
            let Type::Cube(schema) = dtype.domain else {
                return Err("cube level requires a cube metric".into());
            };
            let Value::Metric(plan) = value.value else {
                return Err("cube level requires a metric".into());
            };
            let population = self.source(metric, &formula, &plan.source)?;
            let input = population.plan().ok_or("cube level has no input")?;
            let identity = self.allocate(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Field {
                    plan: input,
                    name: crate::model::FACT_IDENTITY.into(),
                },
            })?;
            let mut axes = Vec::new();
            let mut conditions = population.dimension_filter.into_iter().collect::<Vec<_>>();
            for (index, role) in schema.roles.keys().enumerate() {
                let present = present.contains(role);
                if present {
                    axes.push(self.cube_axis(identity, index, model::CubeProjection::RawValue)?);
                }
                let flag = self.cube_axis(identity, index, model::CubeProjection::Grouping)?;
                let expected = self.allocate(Expression {
                    meta: Default::default(),
                    kind: ExpressionKind::Literal {
                        value: usize::from(!present).into(),
                    },
                })?;
                conditions.push(self.allocate(Expression {
                    meta: Default::default(),
                    kind: ExpressionKind::Compare {
                        operator: Operator::Equal,
                        left: flag,
                        right: expected,
                    },
                })?);
            }
            let mut keys = axes.into_iter();
            let id_value = if let Some(first) = keys.next() {
                keys.try_fold(first, |left, right| {
                    self.allocate(Expression {
                        meta: Default::default(),
                        kind: ExpressionKind::Call {
                            name: "tuple".into(),
                            arguments: vec![left, right],
                        },
                    })
                })?
            } else {
                self.unit_value()?
            };
            let value = self.independent(|view| view.cell(metric))?;
            let id = self.plan(model::PlanKind::Project, None, None, None, id_value)?;
            let plan = &mut self.plans[id - 1];
            plan.name = "CubeLevel".into();
            plan.input = Some(input);
            plan.conditions = conditions;
            plan.schema.push(model::Column {
                name: super::aggregate::LEVEL_VALUE.into(),
                kind: "variant".into(),
                nullable: true,
                unique: false,
                physical: None,
                expression: Some(value),
                formula: Some(value),
                unused: false,
                value_type: None,
                type_key: None,
                description: None,
            });
            self.nominal_plans.insert(key.clone(), id);
            id
        };
        Ok(model::Source {
            tag: model::SourceKind::Plan,
            id: Some(id),
            key: Some(key),
            ..Default::default()
        })
    }
    fn source(
        &mut self,
        owner: &CellId,
        formula: &CellFormula,
        source: &Source,
    ) -> Result<model::Source> {
        self.independent(|view| view.source_inner(owner, formula, source))
    }
    fn source_inner(
        &mut self,
        owner: &CellId,
        formula: &CellFormula,
        source: &Source,
    ) -> Result<model::Source> {
        if let Some(source) = self.physical_population(source, formula)? {
            return Ok(source);
        }
        match source {
            Source::Unit
            | Source::Nominal {
                domain:
                    Type::Base(super::identity::BaseIdentity::Builtin(
                        super::identity::BuiltinKind::Unit,
                    )),
            } => Ok(model::Source {
                tag: model::SourceKind::Unit,
                ..Default::default()
            }),
            Source::Read { binding } => self.physical_read(binding),
            Source::Input(id) => {
                Self::checked(formula, id)?;
                let (formula, value) = self.load(id)?;
                let source = match value.value {
                    Value::Metric(plan) => plan.source,
                    Value::Set {
                        source: Some(source),
                        ..
                    } => source,
                    Value::Set {
                        plan: super::values::SetPlan::Static(domain),
                        source: None,
                    } => Source::Nominal { domain },
                    Value::Error(cause) => return Err(cause.into()),
                    _ => return Err("source input has no logical source".into()),
                };
                self.source(id, &formula, &source)
            }
            Source::Nominal { .. } => {
                Err("logical dimension has no explicitly selected physical implementation".into())
            }
            Source::Union(parts) => {
                let mut distinct = BTreeMap::new();
                for part in parts {
                    distinct
                        .entry(self.source_key(part, formula)?)
                        .or_insert(part);
                }
                if distinct.len() == 1 {
                    return self.source(owner, formula, distinct.into_values().next().unwrap());
                }
                let key = format!("union:{}", self.source_key(source, formula)?);
                let id = if let Some(id) = self.nominal_plans.get(&key) {
                    *id
                } else {
                    let mut branches = Vec::new();
                    for part in parts {
                        let population = self.source(owner, formula, part)?;
                        let identity = self.expression(
                            owner,
                            formula,
                            Expr::Node(Box::new(crate::formula::Expression {
                                meta: Default::default(),
                                kind: ExpressionKind::Field {
                                    plan: part.clone(),
                                    name: crate::model::FACT_IDENTITY.into(),
                                },
                            })),
                        )?;
                        let branch = if population.grouping().is_some() {
                            self.plan(
                                model::PlanKind::Result,
                                Some(population),
                                None,
                                None,
                                identity,
                            )?
                        } else {
                            let input = population
                                .plan()
                                .ok_or("union component requires a bound plan")?;
                            let branch =
                                self.plan(model::PlanKind::Project, None, None, None, identity)?;
                            let carrier_kind = self.plans[input - 1]
                                .schema
                                .iter()
                                .find(|column| {
                                    Some(&column.name) == self.plans[input - 1].identity.as_ref()
                                })
                                .map(|column| column.kind.clone());
                            let project = &mut self.plans[branch - 1];
                            project.input = Some(input);
                            project.conditions = population.dimension_filter.into_iter().collect();
                            if let Some(kind) = carrier_kind {
                                project.schema[0].kind = kind;
                            }
                            branch
                        };
                        branches.push(branch);
                    }
                    let identity = self.allocate(crate::formula::Expression {
                        meta: Default::default(),
                        kind: ExpressionKind::Null {},
                    })?;
                    let id = self.plan(model::PlanKind::Union, None, None, None, identity)?;
                    let kinds = branches
                        .iter()
                        .map(|id| self.plans[*id - 1].schema[0].kind.as_str())
                        .collect::<BTreeSet<_>>();
                    let carrier_kind = if kinds.len() == 1 {
                        kinds.first().unwrap().to_string()
                    } else {
                        "any".into()
                    };
                    let union = &mut self.plans[id - 1];
                    union.schema[0].kind = carrier_kind;
                    union.branches = branches;
                    self.nominal_plans.insert(key, id);
                    id
                };
                Ok(model::Source {
                    tag: model::SourceKind::Plan,
                    id: Some(id),
                    ..Default::default()
                })
            }
            Source::Product { left, right } => {
                let key = format!("product:{}", self.source_key(source, formula)?);
                let id = if let Some(id) = self.nominal_plans.get(&key) {
                    *id
                } else {
                    // Every ordered role is a separate SQL view, including A×A.
                    // Its only column is the explicit logical fact identity;
                    // neither schemas nor physical discovery define a product.
                    let mut roles = Vec::new();
                    for component in [left.as_ref(), right.as_ref()] {
                        let population = self.source(owner, formula, component)?;
                        let identity = self.expression(
                            owner,
                            formula,
                            Expr::Node(Box::new(crate::formula::Expression {
                                meta: Default::default(),
                                kind: ExpressionKind::Field {
                                    plan: component.clone(),
                                    name: crate::model::FACT_IDENTITY.into(),
                                },
                            })),
                        )?;
                        roles.push(self.plan(
                            model::PlanKind::Result,
                            Some(population),
                            None,
                            None,
                            identity,
                        )?);
                    }
                    let mut parts = Vec::new();
                    for role in &roles {
                        parts.push(self.allocate(crate::formula::Expression {
                            meta: Default::default(),
                            kind: ExpressionKind::Field {
                                plan: *role,
                                name: "value".into(),
                            },
                        })?);
                    }
                    let identity = self.allocate(crate::formula::Expression {
                        meta: Default::default(),
                        kind: ExpressionKind::Call {
                            name: "tuple".into(),
                            arguments: parts,
                        },
                    })?;
                    let id = self.plan(
                        model::PlanKind::Cross,
                        None,
                        Some(roles[0]),
                        Some(roles[1]),
                        identity,
                    )?;
                    self.nominal_plans.insert(key, id);
                    id
                };
                Ok(model::Source {
                    tag: model::SourceKind::Plan,
                    id: Some(id),
                    ..Default::default()
                })
            }
            Source::Filter { input, predicate } => {
                let key = self.source_key(source, formula)?;
                let input = self.source(owner, formula, input)?;
                let predicate = self.expression(owner, formula, predicate.clone())?;
                let predicate = if let Some(previous) = input.dimension_filter {
                    let condition = crate::formula::Expression {
                        meta: Default::default(),
                        kind: ExpressionKind::Boolean {
                            operator: crate::formula::Operator::And,
                            left: previous,
                            right: predicate,
                        },
                    };
                    self.expressions.add(condition)?
                } else {
                    predicate
                };
                Ok(model::Source {
                    key: Some(key),
                    tag: model::SourceKind::Filter,
                    input: Some(Box::new(input)),
                    dimension_filter: Some(predicate),
                    ..Default::default()
                })
            }
            Source::Group { input, dimensions } => {
                let key = self.source_key(source, formula)?;
                let input = self.source(owner, formula, input)?;
                let dimensions = dimensions
                    .iter()
                    .map(|value| self.expression(owner, formula, value.clone()))
                    .collect::<Result<Vec<_>>>()?;
                Ok(model::Source {
                    key: Some(key),
                    tag: model::SourceKind::Group,
                    dimension_filter: input.dimension_filter,
                    input: Some(Box::new(input)),
                    dimensions,
                    ..Default::default()
                })
            }
            Source::Cube { .. } => self.cube_population(owner, formula, source),
            Source::CubeLevel { metric, present } => {
                self.cube_level(source, formula, metric, present)
            }
        }
    }
}
