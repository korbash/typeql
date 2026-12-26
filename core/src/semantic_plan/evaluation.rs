//! Saved inputs for the same semantic operation bodies as declaration calls.
//! No Lua, storage lookups, current name lookups or persistent scratch metadata.
use crate::semantic_plan::subject::projection_relative_to;
use super::{
    source::{self, Kind, ResolvedSource},
    values::{Completed, MetricPlan, MetricType, Source, StaticType, Value},
    Expr, Operand, Type,
};
#[cfg(test)]
use crate::formula::ExpressionKind;
use crate::{
    formula::{Expression, Operator},
    operations::Evaluation,
    storage::{
        cell_operation::{self, Method, Operation},
        CellFormula, CellId, CellInput,
    },
};
use std::collections::BTreeMap;
type Result<T> = std::result::Result<T, crate::CoreError>;
pub(crate) mod identity;
mod aggregate;
mod application;
mod basic;
mod case;
mod premises;
pub(crate) use premises::{FilterAssumptions, Interval, Known, Refinement};
pub(crate) use premises::{truncation_preimage, TruncationTest};
#[cfg(test)]
pub(crate) use premises::End;
pub(crate) use case::{
    current_fact_input, same_fact_population, Assumption, CellSupport, FilterBound, PartPopulation,
    PredicateProof,
};
mod declarations;
mod history;
mod images;
mod inverse;
mod membership;
mod metric_family;
pub(crate) use name_cycles::Visits as CycleVisits;
mod name_cycles;
mod product;
mod scopes;
mod selection;
mod strict;
mod support;
mod top;
mod union;
mod window;
#[cfg(test)]
mod work;

pub(crate) use declarations::{declaration_inputs, is_base_declaration, set_type, when_fields};
#[cfg(test)]
pub(crate) use selection::NameConflict;
pub(crate) use selection::{NameBinding, ReadNames, Selection, SelectionCondition};
pub(crate) struct Evaluator {
    builtins: crate::temporal::Types,
    branches: case::BranchMemo,
    cycle_visits: name_cycles::Visits,
    failed_metric_shapes: BTreeMap<CellId, Option<MetricType>>,
}
/// Read-only access to the builtins and the conditional-property proof.
/// This view cannot evaluate cells, look up names or change the graph.
pub(crate) struct TypeEvidence<'a>(&'a mut Evaluator);

impl TypeEvidence<'_> {
    pub(crate) fn builtins(&self) -> &crate::temporal::Types {
        &self.0.builtins
    }

    pub(crate) fn condition_decision(
        &mut self,
        predicate: CellId,
        facts: &FilterAssumptions,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<super::domains::Decision> {
        self.0
            .condition_decision(predicate, |term| facts.known(term), fetch)
    }

    pub(crate) fn conditional_bound(
        &mut self,
        field: &CellFormula,
        facts: &FilterAssumptions,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Option<Type>> {
        self.0.conditional_bound(field, |term| facts.known(term), fetch)
    }
}

/// A formula result records its chain depth: one more than the deepest cell
/// read while evaluating it. Later stages follow formula sources and plans
/// recursively, so a chain beyond `MAX_FORMULA_DEPTH` is a diagnostic
/// instead of a stack overflow. Scopes, namespaces and compositions are
/// not followed that way and start no chain.
pub(crate) fn evaluate_cell(
    formula: &CellFormula,
    fetch: &mut dyn crate::storage::ReadCells,
    operation: impl FnOnce(&mut dyn crate::storage::ReadCells) -> Result<Completed>,
) -> Result<Completed> {
    let _phase = crate::interrupt::Phase::Evaluation.enter();
    crate::interrupt::check()?;
    use crate::storage::{GraphCell, ReadCells};
    struct DepthReader<'a> {
        base: &'a mut dyn ReadCells,
        inputs: BTreeMap<(CellId, bool), std::sync::Arc<GraphCell>>,
        deepest: u32,
    }
    impl DepthReader<'_> {
        fn input(&mut self, id: &CellId, source_only: bool) -> Result<std::sync::Arc<GraphCell>> {
            crate::interrupt::check()?;
            let key = (*id, source_only);
            if let Some(cell) = self.inputs.get(&key) {
                return Ok(cell.clone());
            }
            let cell = if source_only {
                self.base.source_cell(id)?
            } else {
                self.base.cell(id)?
            };
            self.deepest = self.deepest.max(cell.result.depth);
            self.inputs.insert(key, cell.clone());
            Ok(cell)
        }
    }
    impl ReadCells for DepthReader<'_> {
        fn builtin_types(&self) -> Option<crate::temporal::Types> {
            self.base.builtin_types()
        }

        fn cell(&mut self, id: &CellId) -> Result<std::sync::Arc<GraphCell>> {
            self.input(id, false)
        }

        fn source_cell(&mut self, id: &CellId) -> Result<std::sync::Arc<GraphCell>> {
            self.input(id, true)
        }
    }
    let mut reader = DepthReader {
        base: fetch,
        inputs: BTreeMap::new(),
        deepest: 0,
    };
    let mut value = Type::with_proof_memo(|| -> Result<Completed> {
        let value = operation(&mut reader);
        let value = match value {
            Err(crate::CoreError::Invalid(cause)) => {
                Completed::new(Value::Error(cause.into()), StaticType::Error)?
            }
            Err(crate::CoreError::Semantic(error)) => {
                Completed::new(Value::Error(error), StaticType::Error)?
            }
            other => other?,
        };
        value.validate_inputs(formula)?;
        Ok(value)
    })?;
    if !matches!(
        value.value,
        Value::Metric(_) | Value::Set { .. } | Value::Literal { .. }
    ) {
        return Ok(value);
    }
    value.depth = reader.deepest + 1;
    if value.depth as usize > super::depth::MAX_FORMULA_DEPTH {
        let depth = value.depth;
        value = Completed::new(Value::Error(super::depth::depth_error()), StaticType::Error)?;
        value.depth = depth;
    }
    Ok(value)
}

struct Input {
    cell: CellId,
    formula: CellFormula,
    value: Completed,
}
fn metric(input: &Input) -> Result<(&MetricPlan, &MetricType)> {
    match (&input.value.value, &input.value.r#type) {
        (Value::Metric(plan), StaticType::Metric(dtype)) => Ok((plan, dtype)),
        _ => Err("binary operation requires a metric".into()),
    }
}
impl Evaluator {
    pub(crate) fn new(types: &crate::temporal::Types) -> Result<Self> {
        Ok(Self {
            builtins: types.clone(),
            branches: Default::default(),
            cycle_visits: Default::default(),
            failed_metric_shapes: BTreeMap::new(),
        })
    }
    pub(crate) fn cycle_visits(&mut self) -> &mut CycleVisits {
        &mut self.cycle_visits
    }

    pub(crate) fn builtin(&self, name: &str) -> Option<&Type> {
        self.builtins.get(name)
    }

    pub(crate) fn evidence(&mut self) -> TypeEvidence<'_> {
        TypeEvidence(self)
    }

    /// Re-evaluation under branch assumptions only visits logical operations.
    pub(crate) fn evaluate(
        &mut self,
        formula: &CellFormula,
        mut fetch: impl crate::storage::ReadCells,
    ) -> Result<Completed> {
        evaluate_cell(formula, &mut fetch, |inputs| self.evaluate_operation(formula, inputs))
    }

    pub(crate) fn evaluate_operation(
        &mut self,
        formula: &CellFormula,
        mut fetch: impl crate::storage::ReadCells,
    ) -> Result<Completed> {
        use Operation::*;
        #[cfg(test)]
        work::note(|work| {
            work.rules += 1;
            if work.inside == 0 {
                work.calls += 1;
                work.computed += 1;
                work.solved.insert((formula.id().unwrap(), None));
            }
        });
        match &formula.operation {
            Defined | Witness => self.support(formula, &mut fetch),
            Image => self.image(formula, &mut fetch),
            Family { .. } | FamilyHistory(_) | FamilyChecks | ObjectType
            | HistoryFamily(_) | HistoryBranch(_) | History | HistoryBatch | HistoryProjection(_)
            | Current | KnownKeys | KnownReference => self.history(formula, &mut fetch),
            PreparedProjection(path) => self.prepare_projection(formula, path, &mut fetch),
            PreparedFields(_) => self.prepared_fields(formula, &mut fetch),
            Error(cause) => Completed::new(Value::Error(cause.clone().into()), StaticType::Error),
            OneOf => self.union(formula, &mut fetch),
            Case => self.case(formula, &mut fetch),
            DiscriminatedInverse => self.lookup_call(
                formula,
                Method::Inverse,
                &[cell_operation::Argument::Input(1)],
                &mut fetch,
            ),
            Refine(matched) => self.refine(formula, matched, &mut fetch),
            Binary { operator, operands } => self.binary(formula, *operator, operands, &mut fetch),
            Product { named, fields } => self.product(formula, *named, fields, &mut fetch),
            Call { method, arguments } => match method.evaluator() {
                Evaluation::Aggregate => self.aggregate(formula, *method, arguments, &mut fetch),
                Evaluation::Membership => {
                    self.membership_call(formula, *method == Method::IsNot, arguments, &mut fetch)
                }
                Evaluation::Parameter => self.parameter(formula, arguments, &mut fetch),
                Evaluation::Apply => self.application_call(formula, arguments, &mut fetch),
                Evaluation::Identity if *method == Method::Id => self.fact_identity(formula, arguments, &mut fetch),
                Evaluation::Identity => self.identity_projection(formula, *method, arguments, &mut fetch),
                Evaluation::Lookup => self.lookup_call(formula, *method, arguments, &mut fetch),
                Evaluation::Window => self.window(formula, *method, arguments, &mut fetch),
                Evaluation::Top => self.top(formula, arguments, &mut fetch),
                Evaluation::Inverse => self.inverse(formula, *method, &mut fetch),
                Evaluation::Case | Evaluation::Construction => Err(crate::CoreError::Internal(
                    "method uses a separate formula recipe".into(),
                )),
                Evaluation::Basic(_) => self.basic(formula, Some(*method), arguments, &mut fetch),
            },
            Unary(_) => self.basic(formula, None, &[], &mut fetch),
            MetricFamily { key, groups } => {
                self.metric_family(formula, key, groups.as_ref(), &mut fetch)
            }
            ImportOptions {
                consumer,
                import,
                unknown,
            } => Self::import_options(consumer, import, unknown),
            Scope(_)
            | Member(_)
            | PiecewiseMember(_)
            | Interface(_)
            | NamedValue { .. }
            | Set(_)
            | SetExpression { .. }
            | Dimension { .. }
            | CheckDimensionParent
            | BaseKeyType
            | CheckFieldDestination { .. }
            | SourceField { .. }
            | Unit
            | Literal(_)
            | TypedLiteral { .. }
            | Formula { .. }

            | LiftLiteral
            | Namespace(_)
            | CodeExport(_)
            | Composition(_) => self.declaration(formula, &mut fetch),
            #[cfg(test)]
            Fixture(crate::storage::test_support::FixtureOperation(operation, _)) => {
                return Err(crate::CoreError::Internal(format!(
                    "cell operation {operation} has no saved evaluator"
                )))
            }
            _ => Err(crate::CoreError::Internal(
                "unexpected operation in logical evaluation".into(),
            )),
        }
    }

    fn binary(
        &mut self,
        formula: &CellFormula,
        operator: Operator,
        literals: &[Option<cell_operation::Datum>; 2],
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        let mut inputs = Vec::new();
        for input in &formula.inputs {
            let CellInput::Cell(cell) = input else {
                continue;
            };
            let (input_formula, value) = fetch.read(cell)?;
            value.validate_inputs(&input_formula)?;
            if let Value::Error(cause) = &value.value {
                return Completed::new(Value::Error(cause.clone()), StaticType::Error);
            }
            inputs.push(Input {
                cell: cell.clone(),
                formula: input_formula,
                value,
            });
        }
        if let Some(result) = self.strict_null(
            &inputs,
            literals.iter().flatten().any(|value| value.is_null()),
            fetch,
        )? {
            return Ok(result);
        }
        // A typed constant such as `tq.value(tq.Integer, 1)` is a value on
        // the Unit fact, like an operation over two constants.
        let unit = self.builtins.require("Unit")?.clone();
        let first_type = inputs
            .iter()
            .find_map(|input| metric(input).ok().map(|(_, dtype)| dtype.clone()))
            .or_else(|| {
                inputs.iter().find_map(|input| match &input.value.r#type {
                    StaticType::Literal(dtype) => Some(MetricType {
                        domain: unit.clone(),
                        result: dtype.clone(),
                    }),
                    _ => None,
                })
            })
            .ok_or("binary operation requires a metric")?;
        let null = self.builtins.require("Null")?;
        let first_result = first_type.result.clone();
        let expected = crate::semantics::scalar(&first_result, null, false)?.dtype;
        let mut next = inputs.iter();
        let mut operands = Vec::new();
        for literal in literals {
            let Some(literal) = literal else {
                let input = next.next().ok_or_else(|| {
                    crate::CoreError::Internal("binary formula lost a cell operand".into())
                })?;
                operands.push(self.basic_input(input, fetch)?.value);
                continue;
            };
            {
                let value = literal;
                let plan = super::binary_literal(value, &expected, &self.builtins)?;
                let carrier = self.builtins.require(value.scalar_builtin()?)?;
                let dtype = if value.is_null() {
                    carrier.to_owned()
                } else {
                    carrier.literal(value)?
                };
                let arg = plan.plan;
                operands.push(Operand {
                    expression: arg,

                    dtype: plan.dtype,
                    value_type: dtype,
                    shape: crate::model::MetricShape::Scalar,
                    nullable: plan.nullable,
                    source: Source::Unit,
                    source_key: Source::Unit.comparison_key()?,
                    parameter: false,
                    literal: true,
                    literal_integral: None,
                });
            }
        }
        if next.next().is_some() {
            return Err(crate::CoreError::Internal(
                "binary formula has extra cell operands".into(),
            ));
        }
        let mut operands = operands.into_iter();
        let name = if operator == Operator::Concat {
            ".."
        } else {
            operator.as_str()
        };
        let result = super::binary(
            operator,
            operands.next().unwrap(),
            operands.next().unwrap(),
            &self.builtins,
        )
        .map_err(|error| source_mismatch(error, name, &inputs, fetch))?;
        let scalar = crate::semantics::scalar(&result.returns, null, result.nullable)?;
        let domain = match result.source.declared_input()? {
            Some(id) => metric(
                inputs
                    .iter()
                    .find(|i| i.cell == *id)
                    .ok_or_else(broken("binary source is not an input"))?,
            )?
            .1
            .domain
            .clone(),
            None => first_type.domain.clone(),
        };
        let properties = crate::metric_properties::Properties {
            nullable: scalar.nullable,
        };
        let value = MetricPlan {
            shape: crate::model::MetricShape::Scalar,
            source: result.source,
            expression: result.expression,

            properties,
            unique: false,
        };
        Completed::new(
            Value::Metric(value),
            StaticType::Metric(MetricType {
                domain,
                result: scalar.returns,
            }),
        )
    }
}

#[cfg(test)]
mod tests;

/// A formula and its inputs always agree, so this is no error of the model.
fn broken(invariant: &'static str) -> impl FnOnce() -> crate::CoreError {
    move || crate::CoreError::Internal(invariant.into())
}

/// The set a metric is read on, as its author wrote it: a published name
/// and the filters over it (`None`: it has no such description).
fn read_set(metric: CellId, fetch: &mut dyn crate::storage::ReadCells) -> Result<Option<String>> {
    use crate::storage::CellNameKey;
    let cell = fetch.cell(&metric)?;
    let Value::Metric(plan) = &cell.result.value else {
        return Ok(None);
    };
    let mut source = plan.source.clone();
    let mut filters = Vec::new();
    let base = loop {
        crate::interrupt::check()?;
        source = match source {
            Source::Filter { input, predicate, .. } => {
                let test = match &predicate {
                    Expr::Input(test) => match &fetch.cell(test)?.formula.operation {
                        Operation::Member(member) => member.name.clone(),
                        _ => None,
                    },
                    _ => None,
                };
                filters.push(test.unwrap_or_else(|| "…".into()));
                *input
            }
            Source::Input(set) => {
                let cell = fetch.cell(&set)?;
                if let Operation::NamedValue { key: key @ CellNameKey::Object { .. }, .. } = &cell.formula.operation {
                    break key.diagnostic();
                }
                match &cell.result.value {
                    Value::Set { source: Some(source), .. } => source.clone(),
                    Value::Set { source: None, .. } => match &cell.result.r#type {
                        StaticType::Set(dtype) => break dtype.qualified()?,
                        _ => return Ok(None),
                    },
                    Value::Metric(plan) => plan.source.clone(),
                    _ => return Ok(None),
                }
            }
            Source::Nominal { domain } => break domain.qualified()?,
            _ => return Ok(None),
        };
    };
    Ok(Some(filters.iter().rev().fold(base, |set, test| format!("{set}:filter({test})"))))
}

/// Names the domains of operands whose facts differ, instead of the kernel's
/// anonymous source keys (for example `Deal.amount / Deal.amount:sum()`).
fn source_mismatch(
    error: crate::CoreError,
    name: &str,
    inputs: &[Input],
    fetch: &mut dyn crate::storage::ReadCells,
) -> crate::CoreError {
    let crate::CoreError::Invalid(cause) = &error else {
        return error;
    };
    if !cause.starts_with("metric source mismatch") {
        return error;
    }
    let mut receiver: Option<(super::values::ResolvedSourceKey, Type, CellId)> = None;
    for input in inputs {
        let (Value::Metric(_), StaticType::Metric(dtype)) =
            (&input.value.value, &input.value.r#type)
        else {
            continue;
        };
        let resolved = match source::for_cell(&input.cell, fetch) {
            Ok(resolved) => resolved,
            Err(failure) if failure.is_ill_typed() => return error,
            Err(failure) => return failure,
        };
        let key = resolved.comparison_key();
        let parameter = match super::values::is_parameter(&input.cell, &mut *fetch) {
            Ok(parameter) => parameter,
            Err(failure) if failure.is_ill_typed() => false,
            Err(failure) => return failure,
        };
        if key.is_unit() || parameter {
            continue;
        }
        match &receiver {
            None => receiver = Some((key, dtype.domain.clone(), input.cell)),
            Some((first, domain, cell)) if *first != key => {
                let (Ok(mut other), Ok(mut domain)) = (dtype.domain.qualified(), domain.qualified()) else {
                    return error;
                };
                // Two selections of one set have one type. Name the sets
                // themselves wherever both have a description.
                match (read_set(input.cell, fetch), read_set(*cell, fetch)) {
                    (Ok(Some(operand)), Ok(Some(set))) => (other, domain) = (operand, set),
                    (Err(failure), _) | (_, Err(failure)) if !failure.is_ill_typed() => return failure,
                    _ => {}
                }
                if other == domain {
                    other = format!("another selection of {other}");
                }
                return format!(
                    "{name} operand on {other} is not applicable to receiver domain {domain}; \
                     the operands of one operation are read on one set"
                )
                .into();
            }
            _ => {}
        }
    }
    error
}
