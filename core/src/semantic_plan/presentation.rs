//! One-way presentation of immutable owned plans to the existing Rust SQL
//! compiler. Local expression/plan ids never leave this closed graph and never
//! become model identity, saved formulas or mutable native plan authority.
use super::{
    values::{Completed, ExpressionPlan, Source, Value},
    Expr, Type,
};
use crate::{
    formula::{Expressions, FormulaSource},
    model,
    storage::{CellFormula, CellId, CellInput},
};
use std::collections::{BTreeMap, BTreeSet};
type Result<T> = std::result::Result<T, crate::CoreError>;
pub(crate) fn graph(
    cell: &CellId,
    name: &str,
    dialect: &str,
    fetch: impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    binding: impl FnMut(&CellId, &Type) -> Result<model::Plan>,
) -> Result<crate::sql::Graph> {
    let mut view = View {
        fetch,
        binding,
        expressions: Expressions::standalone(),
        plans: Vec::new(),
        nominal_plans: BTreeMap::new(),
        cells: BTreeMap::new(),
        active: BTreeSet::new(),
        native: None,
    };
    let (formula, value) = view.load(cell)?;
    let source = match &value.value {
        Value::Metric(plan) => view.source(cell, &formula, &plan.source)?,
        _ => return Err("SQL entry is not a metric".into()),
    };
    let expression = view.cell(cell)?;
    Ok(crate::sql::Graph {
        version: 1,
        expressions: view.expressions,
        plans: view.plans,
        entries: vec![crate::sql::Entry {
            name: name.into(),
            expression,
        }],
        source,
        row_plan: None,
        export_grouping: false,
        grouping: None,
        dialect: dialect.into(),
    })
}
pub(crate) struct Native {
    pub expression: usize,
    pub formula: usize,
    pub source: model::Source,
}
/// Same owned AST traversal, allocating only transport views of immutable data.
pub(crate) fn native(
    cell: &CellId,
    fetch: impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    binding: impl FnMut(&CellId, &Type) -> Result<model::Plan>,
    allocate: &mut dyn FnMut(crate::formula::Expression) -> Result<usize>,
) -> Result<Native> {
    let mut view = View {
        fetch,
        binding,
        expressions: Expressions::standalone(),
        plans: Vec::new(),
        nominal_plans: BTreeMap::new(),
        cells: BTreeMap::new(),
        active: BTreeSet::new(),
        native: Some(allocate),
    };
    let (formula, value) = view.load(cell)?;
    let Value::Metric(plan) = value.value else {
        return Err("native expression view is not a metric".into());
    };
    let source = view.source(cell, &formula, &plan.source)?;
    let expression = view.cell(cell)?;
    let formula = view.expression(cell, &formula, plan.formula)?;
    Ok(Native {
        expression,
        formula,
        source,
    })
}
struct View<'a, R, B> {
    fetch: R,
    binding: B,
    native: Option<&'a mut dyn FnMut(crate::formula::Expression) -> Result<usize>>,
    expressions: Expressions,
    plans: Vec<model::Plan>,
    nominal_plans: BTreeMap<String, usize>,
    cells: BTreeMap<CellId, usize>,
    active: BTreeSet<CellId>,
}
impl<R, B> View<'_, R, B>
where
    R: FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    B: FnMut(&CellId, &Type) -> Result<model::Plan>,
{
    fn load(&mut self, id: &CellId) -> Result<(CellFormula, Completed)> {
        let (formula, value) = (self.fetch)(id)?;
        value.validate_inputs(&formula)?;
        Ok((formula, value))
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
        if let Some(result) = self.cells.get(id) {
            return Ok(*result);
        }
        if !self.active.insert(id.clone()) {
            return Err("cycle in owned expression inputs".into());
        }
        let (formula, value) = self.load(id)?;
        let expression = match value.value {
            Value::Metric(plan) => plan.expression,
            Value::Literal { expression } => expression,
            Value::Set {
                source: Some(source),
                ..
            } => Expr::Node(Box::new(crate::formula::Expression::Field {
                meta: Default::default(),
                plan: source,
                name: "__typeql_fact_identity".into(),
            })),
            Value::Error(cause) => return Err(cause.into()),
            _ => return Err("expression input is not a metric or literal".into()),
        };
        let result = self.expression(id, &formula, expression)?;
        self.active.remove(id);
        self.cells.insert(id.clone(), result);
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
                let components = super::values::pair_components(&input, |id| self.load(id))?;
                let (owner, formula, expression) = components
                    .into_iter()
                    .nth(index)
                    .ok_or("pair component is out of bounds")?;
                self.expression(&owner, &formula, expression)
            }
            Expr::Apply { function, receiver } => {
                Self::checked(formula, &function)?;
                Self::checked(formula, &receiver)?;
                let (function_formula, function_value) = self.load(&function)?;
                let (receiver_formula, receiver_value) = self.load(&receiver)?;
                let function_source = match &function_value.value {
                    Value::Metric(plan) => &plan.source,
                    Value::Error(cause) => return Err(cause.clone().into()),
                    _ => return Err("application input is not a function".into()),
                };
                let receiver_source = match &receiver_value.value {
                    Value::Set {
                        source: Some(source),
                        ..
                    } => source,
                    _ => {
                        return Err(crate::CoreError::Internal(
                            "owned pullback presentation is not connected yet".into(),
                        ))
                    }
                };
                let function_source =
                    super::values::resolve_source(function_source, &function_formula, |id| {
                        let (formula, value) = self.load(id)?;
                        Ok((formula, value.value))
                    })?;
                let receiver_source =
                    super::values::resolve_source(receiver_source, &receiver_formula, |id| {
                        let (formula, value) = self.load(id)?;
                        Ok((formula, value.value))
                    })?;
                if function_source.comparison_key()? != receiver_source.comparison_key()? {
                    return Err(crate::CoreError::Internal(
                        "owned projected application presentation is not connected yet".into(),
                    ));
                }
                self.cell(&function)
            }
            Expr::Node(node) => {
                // Convert the three typed reference families separately so the
                // mapper never has aliases to mutable view state. No JSON walk.
                let mut expressions = Vec::new();
                let mut plans = Vec::new();
                let mut sources = Vec::new();
                node.visit_refs(
                    &mut |value| {
                        expressions.push(value.clone());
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
                    .map(|value| self.expression(owner, formula, value))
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
                if let crate::formula::Expression::Aggregate {
                    meta,
                    metric_source: Some(FormulaSource::Data(source)),
                    ..
                } = &mut node
                {
                    if let Some(predicate) = source.dimension_filter {
                        meta.dimension_filter = Some(match meta.dimension_filter {
                            None => predicate,
                            Some(previous) => {
                                let condition = crate::formula::Expression::Boolean {
                                    meta: Default::default(),
                                    operator: crate::formula::Operator::And,
                                    left: previous,
                                    right: predicate,
                                };
                                match self.native.as_mut() {
                                    Some(allocate) => allocate(condition)?,
                                    None => self.expressions.add(condition)?,
                                }
                            }
                        });
                    }
                }
                match self.native.as_mut() {
                    Some(allocate) => allocate(node),
                    None => self.expressions.add(node),
                }
            }
        }
    }
    fn source_key(&mut self, source: &Source, formula: &CellFormula) -> Result<String> {
        use sha2::{Digest, Sha256};
        let resolved = super::values::resolve_source(source, formula, |id| {
            let (formula, value) = self.load(id)?;
            Ok((formula, value.value))
        })?;
        Ok(format!(
            "owned:{:x}",
            Sha256::digest(crate::storage::canonical_key(&resolved)?)
        ))
    }
    fn source(
        &mut self,
        owner: &CellId,
        formula: &CellFormula,
        source: &Source,
    ) -> Result<model::Source> {
        match source {
            Source::Unit => Ok(model::Source {
                tag: "unit".into(),
                ..Default::default()
            }),
            Source::Input(id) => {
                Self::checked(formula, id)?;
                let (formula, value) = self.load(id)?;
                let source = match value.value {
                    Value::Metric(plan) => plan.source,
                    Value::Set {
                        source: Some(source),
                        ..
                    } => source,
                    Value::Error(cause) => return Err(cause.into()),
                    _ => return Err("source input has no logical source".into()),
                };
                self.source(id, &formula, &source)
            }
            Source::Nominal { domain } => {
                let key = domain.hash()?;
                let id = if let Some(id) = self.nominal_plans.get(&key) {
                    *id
                } else {
                    let mut plan = (self.binding)(owner, domain)?;
                    let id = if self.native.is_some() {
                        plan.id
                    } else {
                        let id = self.plans.len() + 1;
                        plan.id = id;
                        self.plans.push(plan);
                        id
                    };
                    self.nominal_plans.insert(key, id);
                    id
                };
                Ok(model::Source {
                    tag: "plan".into(),
                    id: Some(id),
                    ..Default::default()
                })
            }
            Source::Filter { input, predicate } => {
                let key = self.source_key(source, formula)?;
                let input = self.source(owner, formula, input)?;
                let predicate = self.expression(owner, formula, predicate.clone())?;
                let predicate = if let Some(previous) = input.dimension_filter {
                    let condition = crate::formula::Expression::Boolean {
                        meta: Default::default(),
                        operator: crate::formula::Operator::And,
                        left: previous,
                        right: predicate,
                    };
                    match self.native.as_mut() {
                        Some(allocate) => allocate(condition)?,
                        None => self.expressions.add(condition)?,
                    }
                } else {
                    predicate
                };
                Ok(model::Source {
                    key: Some(key),
                    tag: "filter".into(),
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
                    tag: "group".into(),
                    dimension_filter: input.dimension_filter,
                    input: Some(Box::new(input)),
                    dimensions,
                    ..Default::default()
                })
            }
        }
    }
}
