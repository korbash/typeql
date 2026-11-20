//! Saved operands adapt to the same product body used by ordinary construction.
use super::*;
use crate::metric_properties::PropertyDeclaration;
use crate::temporal::Builtins;
impl Evaluator {
    /// Initial declarations and saved substitution consume this same parent.
    pub(super) fn projection(
        &mut self,
        formula: &CellFormula,
        member: &cell_operation::Member,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let cell = formula
            .inputs
            .iter()
            .find_map(|input| match input {
                CellInput::Cell(cell) => Some(cell),
                _ => None,
            })
            .ok_or("projection has no parent")?;
        let (parent_formula, parent) = fetch(cell)?;
        parent.validate_inputs(&parent_formula)?;
        self.require_public_fact(cell, &parent, fetch)?;
        if let Value::Error(cause) = &parent.value {
            return Completed::new(Value::Error(cause.clone()), StaticType::Error);
        }
        let (domain, result, mut properties) = match (&parent.value, &parent.r#type) {
            (Value::Metric(plan), StaticType::Metric(dtype)) => {
                if !matches!(
                    plan.shape,
                    crate::model::MetricShape::Scalar | crate::model::MetricShape::Pair { .. }
                ) {
                    return Err("projection requires a scalar product or pair".into());
                }
                (
                    dtype.domain.clone(),
                    dtype.result.clone(),
                    plan.properties.clone(),
                )
            }
            (Value::Set { .. }, StaticType::Set(dtype)) => (
                dtype.clone(),
                dtype.clone(),
                crate::metric_properties::Properties {
                    nullable: false,
                    unused: false,
                    unused_origins: None,
                },
            ),
            _ => return Err("projection requires a product dimension or metric value".into()),
        };
        let null = self.builtins.require("Null")?.to_owned();
        let name = member.name.as_deref().ok_or("projection has no name")?;
        let path = super::super::product::projection_path(&result, name, &null)?
            .ok_or_else(|| crate::CoreError::Invalid(format!("no metric {name} in scope")))?;
        let expression = Expr::Input(cell.clone());
        let (expression, returns) =
            super::super::product::project(expression, &result, &path, &null)?;
        let nullable = !returns.disjoint(&null)?;
        properties.nullable = nullable;
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: Source::Input(cell.clone()),
                expression,
                properties,
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: returns,
            }),
        )
    }
    pub(super) fn product(
        &mut self,
        formula: &CellFormula,
        pair: bool,
        named: bool,
        fields: &[cell_operation::Component],
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let mut inputs = Vec::new();
        for input in &formula.inputs {
            let CellInput::Cell(cell) = input else {
                continue;
            };
            let (formula, value) = fetch(cell)?;
            value.validate_inputs(&formula)?;
            if let Value::Error(cause) = &value.value {
                return Completed::new(Value::Error(cause.clone()), StaticType::Error);
            }
            inputs.push(Input {
                cell: cell.clone(),
                formula,
                value,
            });
        }
        let mut values = Vec::new();
        let mut names = Vec::new();
        let mut parents = Vec::new();
        for field in fields {
            if named {
                names.push(field.name.clone().ok_or("missing field name")?);
            }
            let value = if let Some(index) = field.value.input() {
                let input = inputs.get(index).ok_or("product lost an input")?;
                match (&input.value.value, &input.value.r#type) {
                    (Value::Metric(plan), StaticType::Metric(_)) => {
                        parents.push(plan.parent_properties());
                        self.basic_input(input, fetch)?.value
                    }
                    (Value::Literal { .. }, StaticType::Literal(_)) => {
                        self.basic_input(input, fetch)?.value
                    }
                    _ => return Err("product requires scalar metrics".into()),
                }
            } else {
                self.basic_literal(&field.value, None)?.value
            };
            values.push(value);
        }
        let shape = if pair {
            let mut contains_rollup = false;
            for value in &values {
                contains_rollup |= super::aggregate::cube_marker(&value.expression, fetch)?;
            }
            crate::model::MetricShape::Pair {
                components: values.len(),
                contains_rollup,
            }
        } else {
            crate::model::MetricShape::Scalar
        };
        let result = super::super::product::apply(pair, named.then_some(names.as_slice()), values)?;
        let domain = match &result.source {
            Source::Input(id) => match &inputs
                .iter()
                .find(|input| &input.cell == id)
                .ok_or("product source is not an input")?
                .value
                .r#type
            {
                StaticType::Metric(dtype) => dtype.domain.clone(),
                _ => return Err("product source has no metric domain".into()),
            },
            Source::Unit => Type::Base(super::super::identity::BaseIdentity::Builtin(
                super::super::identity::BuiltinKind::Unit,
            )),
            _ => {
                return Err(crate::CoreError::Internal(
                    "product produced an undeclared source".into(),
                ))
            }
        };
        let properties = crate::metric_properties::infer_properties(
            PropertyDeclaration {
                shape,
                nullable: Some(false),
                explicit_returns: true,
                unused: false,
                unused_origins: None,
                name: None,
            },
            &parents,
        );
        Completed::new(
            Value::Metric(MetricPlan {
                shape,
                source: result.source,
                expression: result.expression,

                properties,
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: result.returns,
            }),
        )
    }
}
