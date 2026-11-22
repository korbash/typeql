//! Saved inputs for the same semantic operation bodies as declaration calls.
//! No Lua, storage lookups, current name lookups or persistent scratch metadata.
use super::{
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
mod aggregate;
mod application;
mod basic;
mod case;
mod declarations;
mod implementation;
mod inference;
mod images;
mod membership;
mod metric_family;
mod name_cycles;
mod product;
mod scopes;
mod selection;
mod support;
mod top;
mod union;
mod window;

#[cfg(test)]
pub(crate) use selection::NameConflict;
pub(crate) use selection::{NameBinding, Selection, SelectionCondition};
pub(crate) use declarations::is_base_declaration;
pub(crate) struct Evaluator {
    builtins: crate::temporal::Types,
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
        })
    }
    pub(super) fn builtin(&self, name: &str) -> Option<&Type> {
        self.builtins.get(name)
    }

    pub(crate) fn evaluate(
        &mut self,
        formula: &CellFormula,
        mut fetch: impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        use Operation::*;
        let value = match &formula.operation {
            Defined | Witness => self.support(formula, &mut fetch),
            Image => self.image(formula, &mut fetch),
            PreparedProjection(path) => self.prepare_projection(formula, path, &mut fetch),
            PreparedFields(_) => self.prepared_fields(formula, &mut fetch),
            ImplementationRead(_) | ImplementationColumn(_) | ImplementationRecovery { .. } => {
                self.implementation(formula, &mut fetch)
            }
            Error(cause) => Completed::new(Value::Error(cause.clone().into()), StaticType::Error),
            OneOf => self.union(formula, &mut fetch),
            Case => self.case(formula, &mut fetch),
            Binary { operator, operands } => self.binary(formula, *operator, operands, &mut fetch),
            Product {
                named,
                fields,
            } => self.product(formula, *named, fields, &mut fetch),
            Call { method, arguments } => match method.evaluator() {
                Evaluation::Aggregate => self.aggregate(formula, *method, arguments, &mut fetch),
                Evaluation::Membership => {
                    self.membership_call(formula, *method == Method::IsNot, arguments, &mut fetch)
                }
                Evaluation::Parameter => self.parameter(formula, arguments, &mut fetch),
                Evaluation::Apply => self.application_call(formula, arguments, &mut fetch),
                Evaluation::Lookup => self.lookup_call(formula, *method, arguments, &mut fetch),
                Evaluation::Window => self.window(formula, *method, arguments, &mut fetch),
                Evaluation::Top => self.top(formula, arguments, &mut fetch),
                Evaluation::Case | Evaluation::Construction => Err(crate::CoreError::Internal(
                    "method uses a separate formula recipe".into(),
                )),
                Evaluation::Basic(_) => self.basic(formula, Some(*method), arguments, &mut fetch),
            },
            Unary(_) => self.basic(formula, None, &[], &mut fetch),
            MetricFamily { key, groups } => {
                self.metric_family(formula, key, groups.as_ref(), &mut fetch)
            }
            Scope(_)
            | Member(_)
            | Interface(_)
            | NamedValue { .. }
            | Set(_)
            | SetExpression { .. }
            | Dimension { .. }
            | SourceField { .. }
            | Unit
            | Literal(_)
            | TypedLiteral { .. }
            | Formula { .. }
            | DisplayFormula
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
        };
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
    }
    fn binary(
        &mut self,
        formula: &CellFormula,
        operator: Operator,
        literals: &[Option<cell_operation::Datum>; 2],
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let mut inputs = Vec::new();
        for input in &formula.inputs {
            let CellInput::Cell(cell) = input else {
                continue;
            };
            let (input_formula, value) = fetch(cell)?;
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
        let first_type = inputs
            .iter()
            .find_map(|input| metric(input).ok().map(|(_, dtype)| dtype))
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
        let result = super::binary(
            operator,
            operands.next().unwrap(),
            operands.next().unwrap(),
            &self.builtins,
        )?;
        let scalar = crate::semantics::scalar(&result.returns, null, result.nullable)?;
        let domain = match result.source.declared_input()? {
            Some(id) => metric(
                inputs
                    .iter()
                    .find(|i| i.cell == *id)
                    .ok_or("binary source is not an input")?,
            )?
            .1
            .domain
            .clone(),
            None => first_type.domain.clone(),
        };
        let properties =
            inferred_properties(crate::model::MetricShape::Scalar, scalar.nullable, &inputs);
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

fn inferred_properties<'a>(
    shape: crate::model::MetricShape,
    nullable: bool,
    inputs: impl IntoIterator<Item = &'a Input>,
) -> crate::metric_properties::Properties {
    use crate::metric_properties::{infer_properties, PropertyDeclaration};
    let parents = inputs
        .into_iter()
        .filter_map(|input| metric(input).ok().map(|(plan, _)| plan.parent_properties()))
        .collect::<Vec<_>>();
    infer_properties(
        PropertyDeclaration {
            shape,
            nullable: Some(nullable),
            explicit_returns: false,
            unused: false,
            unused_origins: None,
            name: None,
        },
        &parents,
    )
}

#[cfg(test)]
mod tests;
