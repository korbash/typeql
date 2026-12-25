//! Saved operands adapt to the same product body used by ordinary construction.
use super::*;
impl Evaluator {
    /// Initial declarations and saved substitution consume this same parent.
    pub(super) fn projection(
        &mut self,
        formula: &CellFormula,
        member: &cell_operation::Member,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        let cell = formula
            .inputs
            .iter()
            .find_map(|input| match input {
                CellInput::Cell(cell) => Some(cell),
                _ => None,
            })
            .ok_or_else(broken("projection has no parent"))?;
        let (parent_formula, parent) = fetch.read(cell)?;
        parent.validate_inputs(&parent_formula)?;
        self.require_public_fact(cell, &parent, fetch)?;
        if let Value::Error(cause) = &parent.value {
            return Completed::new(Value::Error(cause.clone()), StaticType::Error);
        }
        let (domain, result, mut properties) = match (&parent.value, &parent.r#type) {
            (Value::Metric(plan), StaticType::Metric(dtype)) => {
                crate::metrics::require_scalar(plan.shape, "projection")?;
                (
                    dtype.domain.clone(),
                    dtype.result.clone(),
                    plan.properties.clone(),
                )
            }
            (Value::Set { .. }, StaticType::Set(dtype)) => (
                dtype.clone(),
                dtype.clone(),
                crate::metric_properties::Properties { nullable: false },
            ),
            _ => return Err("projection requires a product dimension or metric value".into()),
        };
        let null = self.builtins.require("Null")?.to_owned();
        let name = member.name.as_deref().ok_or("projection has no name")?;
        let (expression, returns) = if result == null {
            (Expr::Node(Box::new(crate::formula::Expression {
                meta: crate::formula::Metadata::default(),
                kind: crate::formula::ExpressionKind::Null {},
            })), null.clone())
        } else {
            let projection = result.role_projection(name, &null)?.ok_or_else(|| {
                crate::CoreError::from(crate::error::SemanticError::new(
                    crate::error::SemanticErrorKind::MissingMetric,
                    if member.scope.is_none() && name.bytes().all(|byte| byte.is_ascii_digit()) {
                        format!("tuple position {name} is absent")
                    } else {
                        format!("no metric {name} in scope")
                    },
                ))
            })?;
            super::super::product::lower_projection(Expr::Input(*cell), projection)?
        };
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
        named: bool,
        fields: &[cell_operation::Component],
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        let mut inputs = Vec::new();
        for input in &formula.inputs {
            let CellInput::Cell(cell) = input else {
                continue;
            };
            let (formula, value) = fetch.read(cell)?;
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
        for field in fields {
            if named {
                names.push(field.name.clone().ok_or("missing field name")?);
            }
            let value = if let Some(index) = field.value.input() {
                let input = inputs.get(index).ok_or_else(broken("product lost an input"))?;
                match (&input.value.value, &input.value.r#type) {
                    (Value::Metric(_), StaticType::Metric(_))
                    | (Value::Literal { .. }, StaticType::Literal(_)) => {
                        self.basic_input(input, fetch)?.value
                    }
                    _ => return Err("product requires scalar metrics".into()),
                }
            } else {
                self.basic_literal(&field.value, None)?.value
            };
            values.push(value);
        }
        let shape = crate::model::MetricShape::Scalar;
        let result = super::super::product::apply(named.then_some(names.as_slice()), values)?;
        let domain = match result.source.declared_input()? {
            Some(id) => match &inputs
                .iter()
                .find(|input| &input.cell == id)
                .ok_or_else(broken("product source is not an input"))?
                .value
                .r#type
            {
                StaticType::Metric(dtype) => dtype.domain.clone(),
                _ => return Err("product source has no metric domain".into()),
            },
            None => Type::Base(super::super::identity::BaseIdentity::Builtin(
                super::super::identity::BuiltinKind::Unit,
            )),
        };
        let properties = crate::metric_properties::Properties { nullable: false };
        let cells = inputs.iter().map(|input| input.cell).collect::<Vec<_>>();
        let unique = crate::invertibility::image_projection_tuple(fields, &cells, fetch)?
            || named && fields.len() == 2 && crate::history::is_state_key(formula, fetch)?;
        Completed::new(
            Value::Metric(MetricPlan {
                shape,
                source: result.source,
                expression: result.expression,

                properties,
                unique,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: result.returns,
            }),
        )
    }
}
