//! One-way presentation of immutable owned plans to the existing Rust SQL
//! compiler. Local expression/plan ids never leave this closed graph and never
//! become model identity, saved formulas or mutable binding state.
use super::{
    values::{Completed, Source, StaticType, Value},
    Expr, Lookup, Type,
};
use crate::formula::{Expression, ExpressionKind};
use crate::{
    formula::Expressions,
    model,
    storage::{cell_operation::Operation, CellFormula, CellId, CellInput},
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
mod bindings;
mod display;
type Result<T> = std::result::Result<T, crate::CoreError>;
/// Display is a projection of the exact population. No projection column is
/// added to its row identity, and nullable values never become row predicates.
pub(crate) fn project(
    store: &crate::storage::Store,
    cell: &CellId,
    columns: Vec<(String, Option<(CellFormula, Completed)>)>,
) -> Result<crate::sql::Graph> {
    let evaluator = crate::module_graph::cell_evaluator()?;
    let mut temporary = BTreeMap::new();
    let mut selected = Vec::new();
    for (name, application) in columns {
        let Some((formula, value)) = application else {
            let value = store.cell_result_required(cell)?;
            let super::values::StaticType::Set(dtype) = value.r#type else {
                return Err("scalar image has no display type".into());
            };
            selected.push((name, *cell, dtype, true));
            continue;
        };
        if let Value::Error(cause) = &value.value {
            return Err(cause.clone().into());
        }
        let id = formula.id()?;
        temporary.insert(id.clone(), (formula, value));
        let super::values::StaticType::Metric(dtype) = &temporary[&id].1.r#type else {
            return Err("missing display metric type".into());
        };
        selected.push((name, id, dtype.result.clone(), false));
    }
    let mut fetched = HashMap::new();
    let mut view = View {
        fetch: &mut |id: &CellId| -> Result<(CellFormula, Completed)> {
            if let Some(value) = temporary.get(id) {
                return Ok(value.clone());
            }
            if let Some(value) = fetched.get(id) {
                return Ok(Clone::clone(value));
            }
            let value = (
                store.cell_formula(id)?.ok_or("missing SQL input formula")?,
                store.cell_result_required(id)?,
            );
            fetched.insert(*id, value.clone());
            Ok(value)
        },
        physical: store,
        day: evaluator.builtin("Day").cloned(),
        physical_columns: BTreeMap::new(),
        reference_kinds: HashMap::new(),
        complete_vertical_joins: BTreeSet::new(),
        discriminated_columns: BTreeMap::new(),
        active_bindings: BTreeSet::new(),
        decoder_scope: None,
        wanted_metric: None,
        expressions: Expressions::standalone(),
        plans: vec![],
        nominal_plans: BTreeMap::new(),
        cells: BTreeMap::new(),
        active: BTreeSet::new(),
        pullbacks: vec![],
        pullback_scope: 0,
        pullback_scopes: HashMap::new(),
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
    let entries = selected
        .into_iter()
        .map(|(name, column, dtype, implicit)| {
            let expression =
                view.display_value(&name, &column, &dtype, implicit.then_some(cell))?;
            Ok(crate::sql::Entry { name, expression })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(crate::sql::Graph {
        expressions: view.expressions,
        plans: view.plans,
        entries,
        source,
    })
}

#[cfg(test)]
pub(crate) fn dimension(
    store: &crate::storage::Store,
    cell: &CellId,
    columns: Vec<(String, CellId)>,
) -> Result<crate::sql::Graph> {
    let mut evaluator = crate::module_graph::cell_evaluator()?;
    let columns = columns
        .into_iter()
        .map(|(name, metric)| {
            let application = if name == "_value" && metric == *cell {
                None
            } else {
                let formula = CellFormula {
                    operation: Operation::Member(Default::default()),
                    inputs: vec![CellInput::Cell(*cell), CellInput::Cell(metric)],
                };
                let value = evaluator.evaluate(&formula, |id| {
                    Ok((
                        store
                            .cell_formula(id)?
                            .ok_or("missing display metric formula")?,
                        store.cell_result_required(id)?,
                    ))
                })?;
                Some((formula, value))
            };
            Ok((name, application))
        })
        .collect::<Result<Vec<_>>>()?;
    project(store, cell, columns)
}
#[cfg(test)]
fn fixture_identity(operation: &Operation) -> bool {
    matches!(
        operation,
        Operation::SourceField {
            fixture_identity: true,
            ..
        }
    )
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Pullback {
    from: super::values::ResolvedSourceKey,
    parent: usize,
    source: model::Source,
    row: bool,
}
struct View<'a> {
    physical: &'a crate::storage::Store,
    day: Option<Type>,
    physical_columns: BTreeMap<(String, CellId), (usize, String)>,
    reference_kinds: HashMap<String, Option<model::StorageKind>>,
    complete_vertical_joins: BTreeSet<usize>,
    discriminated_columns: BTreeMap<(usize, String), usize>,
    active_bindings: BTreeSet<String>,
    decoder_scope: Option<(String, crate::storage::bindings::Recovery)>,
    /// The declared metric read on the population being lowered: among
    /// several implementations only one implements it (model validation
    /// uses the same criterion).
    wanted_metric: Option<CellId>,
    pullbacks: Vec<Pullback>,
    pullback_scope: usize,
    pullback_scopes: HashMap<(usize, Pullback), usize>,
    fetch: &'a mut dyn FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    expressions: Expressions,
    plans: Vec<model::Relation>,
    nominal_plans: BTreeMap<String, usize>,
    cells: BTreeMap<(Option<String>, usize, CellId), usize>,
    active: BTreeSet<(Option<String>, usize, CellId)>,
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
        let key = (
            self.decoder_scope
                .as_ref()
                .map(|(binding, _)| binding.clone()),
            self.pullback_scope,
            *id,
        );
        let (formula, value) = self.load(id)?;
        {
            if let (super::values::StaticType::Metric(dtype), Value::Metric(metric)) =
                (&value.r#type, &value.value)
            {
                let source_key = self.source_key(&metric.source, &formula)?;
                let declared_field = match &formula.operation {
                    Operation::SourceField { key, .. } => Some(&key.name),
                    _ => None,
                };
                if declared_field.is_some()
                    && !self
                        .physical_columns
                        .contains_key(&(source_key.clone(), id.clone()))
                {
                    self.wanted_metric = Some(id.clone());
                    let result = self.source(id, &formula, &metric.source);
                    self.wanted_metric = None;
                    result?;
                }
                if let Some((plan, name)) = self
                    .physical_columns
                    .get(&(source_key, id.clone()))
                    .cloned()
                {
                    return self.physical_reference(
                        &dtype.domain,
                        plan,
                        name,
                        #[cfg(test)]
                        fixture_identity(&formula.operation),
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
        if let Some(result) = self.cells.get(&key) {
            return Ok(*result);
        }
        if !self.active.insert(key.clone()) {
            return Err("cycle in owned expression inputs".into());
        }
        let dtype = match &value.r#type {
            StaticType::Metric(dtype) => Some(&dtype.result),
            _ => None,
        };
        let expression = match value.value {
            Value::Metric(plan) => plan.expression,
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
        let mut result = self.expression(id, &formula, expression)?;
        if let (Operation::Refine(_), Some(dtype), Some(CellInput::Cell(original))) =
            (&formula.operation, dtype, formula.inputs.first())
        {
            use crate::sql::scalar::PhysicalType;
            if let StaticType::Metric(original) = self.load(original)?.1.r#type {
                let target = PhysicalType::logical(dtype)?;
                let source = PhysicalType::logical(&original.result)?;
                if source != target && target != PhysicalType::Variant && !dtype.is_empty()? {
                    result = self.refine_carrier(result, target)?;
                }
            }
        }
        let result = match dtype {
            Some(dtype) => self.typed_carrier(result, dtype)?,
            None => result,
        };
        self.active.remove(&key);
        self.cells.insert(key, result);
        Ok(result)
    }

    /// An unkeyed aggregate predicate filtering the Unit receiver itself.
    fn unkeyed_on_unit(&mut self, receiver: &CellId, predicate: &CellId) -> Result<bool> {
        let (_, receiver) = self.load(receiver)?;
        let StaticType::Set(domain) = receiver.r#type else {
            return Ok(false);
        };
        if !domain.subtype(&Type::builtin(super::identity::BuiltinKind::Unit))? {
            return Ok(false);
        }
        let (recipe, value) = self.load(predicate)?;
        Ok(matches!(
            value.value,
            Value::Metric(plan) if matches!(
                self.resolve_source(&plan.source, &recipe)?,
                Source::Group { group_key: None, .. }
            )
        ))
    }

    fn typed_carrier(&mut self, value: usize, dtype: &Type) -> Result<usize> {
        // A CASE/COALESCE of different scalar carriers needs VARIANT arms
        // before SQL decides their common type and coerces a value.
        let Some(mut node) = self
            .expressions
            .get(value)
            .filter(|node| {
                matches!(
                    node.kind,
                    ExpressionKind::Case { .. } | ExpressionKind::Coalesce { .. }
                )
            })
            .cloned()
        else {
            return Ok(value);
        };
        let null = Type::builtin(super::identity::BuiltinKind::Null);
        let dtype = dtype.without_null(&null)?;
        if dtype.storage_kind()? == model::StorageKind::Number {
            return self.refine_carrier(value, crate::sql::scalar::PhysicalType::logical(&dtype)?);
        }
        let mut kinds = BTreeSet::new();
        let parts = match dtype.set_node() {
            Some(crate::sets::Node::Union { parts }) => parts.as_slice(),
            _ if dtype.display_scalar_kind(self.day.as_ref())?
                == Some(model::StorageKind::DateTime) =>
            {
                std::slice::from_ref(&dtype)
            }
            _ => return Ok(value),
        };
        for part in parts {
            let kind = if bindings::nominal_domain(part)?.is_some() {
                self.reference_kind(part)?
            } else {
                part.display_scalar_kind(self.day.as_ref())?
            };
            kinds.insert(kind.unwrap_or(part.storage_kind()?));
        }
        if kinds.contains(&model::StorageKind::DateTime)
            && !kinds.contains(&model::StorageKind::Date)
        {
            let arms = match &mut node.kind {
                ExpressionKind::Case { branches, default } => branches
                    .iter_mut()
                    .map(|branch| &mut branch.then_value)
                    .chain(std::iter::once(default))
                    .collect::<Vec<_>>(),
                ExpressionKind::Coalesce { arguments } => arguments.iter_mut().collect(),
                _ => unreachable!("typed conditional expression"),
            };
            for arm in arms {
                *arm = self.allocate(Expression {
                    meta: Default::default(),
                    kind: ExpressionKind::Call {
                        name: "normalize_time_carrier".into(),
                        arguments: vec![*arm],
                    },
                })?;
            }
        }
        if kinds.len() > 1 {
            node.meta.value_kind = Some(model::StorageKind::Any);
        }
        if self.expressions.get(value) == Some(&node) {
            Ok(value)
        } else {
            self.allocate(node)
        }
    }

    fn refine_carrier(
        &mut self,
        value: usize,
        physical: crate::sql::scalar::PhysicalType,
    ) -> Result<usize> {
        self.allocate(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Call {
                name: format!("cast_refined_{}", physical.projection()),
                arguments: vec![value],
            },
        })
    }

    fn expression(
        &mut self,
        owner: &CellId,
        formula: &CellFormula,
        expression: Expr,
    ) -> Result<usize> {
        match expression {
            Expr::Input(id) => {
                Self::checked(formula, &id)?;
                self.cell(&id)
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
                if let Lookup::DiscriminatedInverse { selected } = &lookup {
                    Self::checked(formula, selected)?;
                }
                self.lookup(&function, &receiver, lookup)
            }
            Expr::Node(mut node) => {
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
                        if name == model::FACT_IDENTITY {
                            let variant_union = source
                                .plan()
                                .map(|id| &self.plans[id - 1])
                                .is_some_and(|plan| {
                                    matches!(plan.plan, model::Plan::Union { .. })
                                        && plan.schema[0].kind == model::StorageKind::Any
                                });
                            if variant_union {
                                // Recover the declared string carrier from the
                                // shared value slot of a mixed SQL union.
                                let (_, value) = self.load(owner)?;
                                if matches!(value.r#type, StaticType::Set(ref dtype) if dtype.storage_kind()? == model::StorageKind::String)
                                {
                                    return self.allocate(Expression {
                                        meta: Default::default(),
                                        kind: ExpressionKind::Call {
                                            name: "to_varchar".into(),
                                            arguments: vec![parent],
                                        },
                                    });
                                }
                            }
                            return Ok(parent);
                        }
                        #[cfg(test)]
                        if fixture_identity(&formula.operation) {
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
                                    source_type: Some(Box::new(target)),
                                    ..Default::default()
                                },
                                kind: ExpressionKind::Property { parent, name },
                            }
                        };
                        return self.allocate(value);
                    }
                    if name == crate::model::FACT_IDENTITY {
                        let source = self.source(owner, formula, plan)?;
                        if let Some(group) = source.grouping() {
                            return self.group_identity(group.dimensions());
                        }
                        if source.plan().is_none() {
                            return self.unit_value();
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
                    .map(|value| Ok(Box::new(self.source(owner, formula, &value)?)))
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
                            metric_source: Some(source),
                            ..
                        },
                } = &mut node
                {
                    if let Some(predicate) = source.dimension_filter() {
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
        let scope = std::mem::take(&mut self.pullback_scope);
        let result = lower(self);
        self.pullbacks = outer;
        self.pullback_scope = scope;
        result
    }
    fn substituted<T>(
        &mut self,
        pullback: Pullback,
        lower: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let scope = self.pullback_scope;
        let next = self.pullback_scopes.len() + 1;
        self.pullback_scope = *self
            .pullback_scopes
            .entry((scope, pullback.clone()))
            .or_insert(next);
        self.pullbacks.push(pullback);
        let result = lower(self);
        self.pullbacks.pop();
        self.pullback_scope = scope;
        result
    }
    fn resolved_source_key(
        &mut self,
        source: &Source,
        formula: &CellFormula,
    ) -> Result<super::values::ResolvedSourceKey> {
        self.resolve_source(source, formula)?.comparison_key()
    }
    fn window(
        &mut self,
        owner: &CellId,
        formula: &CellFormula,
        population: Source,
        window: Box<crate::formula::Expression<Expr, Source, Source>>,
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
        let mut parent = self.expression(owner, formula, identity.clone())?;
        if matches!(&window.kind, ExpressionKind::Top { .. }) {
            parent = self.exact_key(parent)?;
        }
        let (key, value, source) = self.independent(|view| {
            let key = view.expression(owner, formula, identity)?;
            if let Expression {
                kind:
                    ExpressionKind::Top {
                        value,
                        by,
                        other,
                        limit,
                        ..
                    },
                ..
            } = *window
            {
                let category = view.expression(owner, formula, value)?;
                let score = view.expression(owner, formula, by)?;
                let fallback = view.expression(owner, formula, other)?;
                let (_, value) = view.load(owner)?;
                let tagged = matches!(value.r#type,
                    super::values::StaticType::Metric(dtype) if dtype.result.needs_fact_key());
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
                value_source: Box::new(source),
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
        let identity = self.exact_key(identity)?;
        let id = self.plan(
            model::Plan::Result {
                result_source: population,
            },
            identity,
        );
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
                kind: model::StorageKind::Any,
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
        let source = model::Source::relation(id);
        let value = self.allocate(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Top {
                value,
                by,
                other,
                limit,
                input_source: Some(Box::new(source.clone())),
            },
        })?;
        Ok((key, value, source))
    }
    fn lookup(&mut self, function: &CellId, receiver: &CellId, lookup: Lookup) -> Result<usize> {
        use crate::formula::{Expression, Metadata};
        let parent = self.cell(receiver)?;
        let parent = if let Lookup::DiscriminatedInverse { selected } = &lookup {
            let guard = self.cell(selected)?;
            self.discriminated_probe(function, parent, guard)?
        } else {
            parent
        };
        self.independent(|view| {
            let (mut source, mut key, mut value, asof, name, recovery) =
                match (&lookup, &view.decoder_scope) {
                    (
                        Lookup::Inverse | Lookup::DiscriminatedInverse { .. },
                        Some((binding, scope)),
                    ) => {
                        let selected = view.physical.physical_inverse(binding, scope, function)?;
                        let recovery = selected.recovery.clone();
                        let (source, key, value) = view.inverse_binding(selected)?;
                        (source, key, value, None, "inverse", Some(recovery))
                    }
                    _ => {
                        let (formula, completed) = view.load(function)?;
                        let Value::Metric(plan) = completed.value else {
                            return Err("lookup input is not a metric".into());
                        };
                        let source = view.source(function, &formula, &plan.source)?;
                        let (key, value, asof, name, recovery) = match lookup {
                            Lookup::Asof { next } => (
                                source.group_key().ok_or("asof lost its grouping key")?,
                                view.cell(function)?,
                                Some(if next {
                                    crate::formula::AsofFallback::Next
                                } else {
                                    crate::formula::AsofFallback::None
                                }),
                                "asof",
                                None,
                            ),
                            Lookup::Inverse | Lookup::DiscriminatedInverse { .. } => {
                                let key = view.cell(function)?;
                                let value = view.expression(
                                    function,
                                    &formula,
                                    Expr::Node(Box::new(Expression {
                                        meta: Metadata::default(),
                                        kind: ExpressionKind::Field {
                                            plan: plan.source.clone(),
                                            name: model::FACT_IDENTITY.into(),
                                        },
                                    })),
                                )?;
                                (
                                    key,
                                    value,
                                    None,
                                    "inverse",
                                    view.physical
                                        .selected_recovery(
                                            &view.source_key(&plan.source, &formula)?,
                                        )?
                                        .map(|(_, recovery)| recovery),
                                )
                            }
                        };
                        (source, key, value, asof, name, recovery)
                    }
                };
            let mut plan = None;
            if let Some(recovery) = recovery {
                let probe = view.load(receiver)?.1.r#type;
                let probe = match &probe {
                    StaticType::Metric(metric) => Some(&metric.result),
                    StaticType::Set(dtype) | StaticType::Literal(dtype) => Some(dtype),
                    _ => None,
                };
                if let (Some(probe), Some(previous)) = (probe, source.plan()) {
                    if let Some(selected) =
                        view.restrict_inverse(&recovery, function, probe, Some(parent), &source)?
                    {
                        let projected =
                            view.expressions
                                .rebind_fields(&[key, value], previous, selected)?;
                        key = projected[0];
                        value = projected[1];
                        source = model::Source::relation(selected);
                        plan = Some(previous);
                    }
                }
            }
            view.allocate(Expression {
                meta: Metadata {
                    plan,
                    asof,
                    name: Some(name.into()),
                    ..Default::default()
                },
                kind: ExpressionKind::MetricRelation {
                    parent,
                    key,
                    value,
                    value_source: Box::new(source),
                },
            })
        })
    }
    fn unit_value(&mut self) -> Result<usize> {
        self.allocate(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Unit {},
        })
    }
    fn apply(&mut self, function: &CellId, receiver: &CellId) -> Result<usize> {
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
        let receiver_population = row
            .then(|| self.resolve_source(&receiver_source, &receiver_formula))
            .transpose()?;
        let receiver_base = receiver_population.as_ref().map(|mut source| {
            while let Source::Filter { input, .. } = source {
                source = input;
            }
            source
        });
        let outer = if let Some(base) = receiver_base {
            let underlying_key = base.comparison_key()?;
            self.pullbacks
                .iter()
                .rev()
                .find(|outer| outer.from == receiver_key || outer.from == underlying_key)
                .map(|outer| (outer.parent, outer.source.clone(), outer.row))
        } else {
            None
        };
        if let (None, Some(Source::Nominal { domain })) = (&outer, receiver_base) {
            // A binding for a narrower population can supply an inherited
            // declaration without replacing the wider function globally.
            self.wanted_metric = Some(function.clone());
            let result = self.source(receiver, &receiver_formula, &receiver_source);
            self.wanted_metric = None;
            let _ = result?;
            let key = self.source_key(&receiver_source, &receiver_formula)?;
            if let Some((plan, name)) = self.physical_columns.get(&(key, function.clone())).cloned()
            {
                return self.physical_reference(
                    domain,
                    plan,
                    name,
                    #[cfg(test)]
                    fixture_identity(&function_formula.operation),
                );
            }
        }
        if row {
            if from_key == receiver_key {
                return self.cell(function);
            }
            if let Some(input) = receiver_base.filter(|_| matches!(from, Source::Group { .. })) {
                // Applying a measure to a post-group filter keeps its original
                // input and grouping keys.
                if input.comparison_key()? == from_key {
                    return self.cell(function);
                }
            }
        }
        if let Some(receiver_base) = receiver_base {
            // A union or product carries logical fact identities. Read
            // properties of its branches by key in their own populations.
            let mut function_base = &from;
            while let Source::Filter { input, .. } = function_base {
                function_base = input;
            }
            let separate_nominal = match (function_base, receiver_base) {
                (Source::Nominal { domain: a }, Source::Nominal { domain: b }) => {
                    a.hash()? != b.hash()?
                }
                _ => false,
            };
            if matches!(receiver_base, Source::Union(_) | Source::Product { .. })
                || separate_nominal
            {
                row = false;
            }
        }
        let (parent, source) = if let Some((parent, source, outer_row)) = outer {
            // A previously substituted scalar carries its fact key even if
            // the formal receiver has no separate population binding.
            row &= outer_row;
            (parent, source)
        } else {
            (
                self.cell(receiver)?,
                self.source(receiver, &receiver_formula, &receiver_source)?,
            )
        };
        // Group application is an exact lookup by its existing logical keys.
        // The group input and its pre-group filters remain untouched.
        let mut underlying = &from;
        while let Source::Filter { input, .. } = underlying {
            underlying = input;
        }
        if matches!(underlying, Source::Group { .. }) {
            let target = self.source(function, &function_formula, &function_source)?;
            let grouped = target.grouping().ok_or("grouped source lost its keys")?;
            let key = self.group_identity(grouped.dimensions())?;
            let value = self.independent(|view| view.cell(function))?;
            return self.allocate(crate::formula::Expression {
                meta: Default::default(),
                kind: ExpressionKind::MetricRelation {
                    parent,
                    key,
                    value,
                    value_source: Box::new(target),
                },
            });
        }
        // A static part of an inverse is read with its requested metric. Keep
        // the lookup nullable by projecting the metric on the target rows
        // before joining, so the metric observes only an existing fact.
        if let Some(inverse) = self.expressions.get(parent).cloned() {
            if let (
                Some(original),
                ExpressionKind::MetricRelation {
                    parent: probe,
                    key,
                    value_source,
                    ..
                },
            ) = (inverse.meta.plan, inverse.kind)
            {
                let target = self.source(function, &function_formula, &function_source)?;
                if matches!(target, model::Source::Plan { id } if id == original) {
                    let restricted = value_source
                        .plan()
                        .expect("bound inverse has a result plan");
                    let value = self.independent(|view| view.cell(function))?;
                    let value = self
                        .expressions
                        .rebind_fields(&[value], original, restricted)?[0];
                    return self.allocate(crate::formula::Expression {
                        meta: Default::default(),
                        kind: ExpressionKind::MetricRelation {
                            parent: probe,
                            key,
                            value,
                            value_source,
                        },
                    });
                }
            }
        }
        let pullback = Pullback {
            from: underlying.comparison_key()?,
            parent,
            source,
            row,
        };
        self.substituted(pullback, |view| view.cell(function))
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
        super::values::population_key(source, formula, &mut self.fetch)
    }
    fn plan(&mut self, plan: model::Plan, identity: usize) -> usize {
        let id = self.plans.len() + 1;
        self.plans.push(model::Relation {
            id,
            plan,
            name: "Product".into(),
            identity: Some("value".into()),
            schema: vec![model::Column {
                name: "value".into(),
                kind: model::StorageKind::Any,
                nullable: false,
                unique: true,
                physical: None,
                expression: Some(identity),
                physical_type: None,
                type_key: None,
                stored_key: None,
                fact_key_column: None,
            }],
            fact_domain: None,
            row_key: None,
        });
        id
    }
    fn exact_key(&mut self, value: usize) -> Result<usize> {
        self.allocate(crate::formula::Expression {
            meta: Default::default(),
            kind: ExpressionKind::ExactKey { value },
        })
    }
    fn keyed_value(&mut self, carrier: usize, key: usize) -> Result<usize> {
        self.allocate(crate::formula::Expression {
            meta: Default::default(),
            kind: ExpressionKind::KeyedValue { carrier, key },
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
            } => Ok(model::Source::Unit),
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
                        let branch = if population.grouping().is_some()
                            || population.plan().is_none()
                        {
                            self.plan(
                                model::Plan::Result {
                                    result_source: population,
                                },
                                identity,
                            )
                        } else {
                            let input = population
                                .plan()
                                .ok_or("union component requires a bound plan")?;
                            let branch = self.plan(
                                model::Plan::Project {
                                    input,
                                    conditions: population.dimension_filter().into_iter().collect(),
                                },
                                identity,
                            );
                            let carrier_kind = self.plans[input - 1]
                                .schema
                                .iter()
                                .find(|column| {
                                    Some(&column.name) == self.plans[input - 1].identity.as_ref()
                                })
                                .map(|column| column.kind);
                            let project = &mut self.plans[branch - 1];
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
                    let kinds = branches
                        .iter()
                        .map(|id| self.plans[*id - 1].schema[0].kind)
                        .collect::<BTreeSet<_>>();
                    let carrier_kind = if kinds.len() == 1 {
                        *kinds.first().unwrap()
                    } else {
                        model::StorageKind::Any
                    };
                    let partition = self.partition_tags(owner)?;
                    let id = self.plan(
                        model::Plan::Union {
                            branches,
                            partition,
                            active_parts: None,
                        },
                        identity,
                    );
                    let union = &mut self.plans[id - 1];
                    union.schema[0].kind = carrier_kind;
                    self.nominal_plans.insert(key, id);
                    id
                };
                Ok(model::Source::relation(id))
            }
            Source::Product {
                left,
                right,
                roles: names,
            } => {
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
                            model::Plan::Result {
                                result_source: population,
                            },
                            identity,
                        ));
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
                        model::Plan::Cross {
                            left: roles[0],
                            right: roles[1],
                            roles: names.clone(),
                        },
                        identity,
                    );
                    self.nominal_plans.insert(key, id);
                    id
                };
                Ok(model::Source::relation(id))
            }
            Source::Filter {
                input: filter_input,
                predicate,
            } => {
                let key = self.source_key(source, formula)?;
                let input = self.source(owner, formula, filter_input)?;
                let predicate = match (filter_input.as_ref(), predicate) {
                    // An unkeyed aggregate is a metric on Unit. On the Unit
                    // receiver it is read from its aggregation stage; any
                    // other receiver is rejected when the filter is typed.
                    (Source::Input(receiver), Expr::Input(predicate))
                        if input.plan().is_none()
                            && input.grouping().is_none()
                            && self.unkeyed_on_unit(receiver, predicate)? =>
                    {
                        Expr::Apply {
                            function: *predicate,
                            receiver: *receiver,
                        }
                    }
                    _ => predicate.clone(),
                };
                let predicate = self.expression(owner, formula, predicate)?;
                let predicate = if let Some(previous) = input.dimension_filter() {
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
                Ok(model::Source::Filter {
                    key,
                    input: Box::new(input),
                    dimension_filter: predicate,
                })
            }
            Source::Image { input, key } => {
                let source_key = self.source_key(source, formula)?;
                let plan = if let Some(plan) = self.nominal_plans.get(&source_key) {
                    *plan
                } else {
                    let input = self.source(owner, formula, input)?;
                    let Expr::Input(key_cell) = key else {
                        return Err("image key must refer to its metric cell".into());
                    };
                    let (_, value) = self.load(key_cell)?;
                    let StaticType::Metric(dtype) = value.r#type else {
                        return Err("image key is not a metric".into());
                    };
                    let kind = dtype
                        .result
                        .display_scalar_kind(self.day.as_ref())?
                        .unwrap_or(dtype.result.storage_kind()?);
                    let key = self.expression(owner, formula, key.clone())?;
                    let population = model::Source::Group {
                        key: Some(source_key.clone()),
                        dimension_filter: input.dimension_filter(),
                        input: Box::new(input),
                        group_key: Some(key),
                    };
                    let plan = self.plan(
                        model::Plan::Image {
                            result_source: population,
                        },
                        key,
                    );
                    self.plans[plan - 1].name = "Image".into();
                    self.plans[plan - 1].schema[0].kind = kind;
                    self.nominal_plans.insert(source_key, plan);
                    plan
                };
                Ok(model::Source::relation(plan))
            }
            Source::Group { input, group_key } => {
                let key = self.source_key(source, formula)?;
                let input = self.source(owner, formula, input)?;
                let group_key = group_key
                    .as_ref()
                    .map(|value| self.expression(owner, formula, value.clone()))
                    .transpose()?;
                Ok(model::Source::Group {
                    key: Some(key),
                    dimension_filter: input.dimension_filter(),
                    input: Box::new(input),
                    group_key,
                })
            }
        }
    }
}
