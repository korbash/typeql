//! Saved operands adapt to the same product body used by ordinary construction.
use super::*;
use crate::metric_create::{ParentProperties, PropertyDeclaration};
use crate::temporal::Builtins;
impl Evaluator {
    /// Initial declarations and saved substitution consume this same parent.
    pub(super) fn projection(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let cell = formula.inputs.iter().find_map(|input| match input {
            CellInput::Cell(cell) => Some(cell), _ => None,
        }).ok_or("projection has no parent")?;
        let (parent_formula, parent) = fetch(cell)?;
        parent.validate_inputs(&parent_formula)?;
        self.require_public_fact(cell,&parent,fetch)?;
        if let Value::Error(cause) = &parent.value {
            return Completed::new(Value::Error(cause.clone()), StaticType::Error);
        }
        let (domain, result, mut properties) = match (&parent.value, &parent.r#type) {
            (Value::Metric(plan), StaticType::Metric(dtype)) => {
                if !matches!(plan.shape, crate::model::MetricShape::Scalar | crate::model::MetricShape::Pair) {
                    return Err("projection requires a scalar product or pair".into());
                }
                (dtype.domain.clone(), dtype.result.clone(), plan.properties.clone())
            }
            (Value::Set { .. }, StaticType::Set(dtype)) => (dtype.clone(), dtype.clone(),
                crate::metric_create::Properties {nullable: false, unused: false, unused_origins: None}),
            _ => return Err("projection requires a product dimension or metric value".into()),
        };
        let result = result.restore(&mut self.sets)?;
        let null = self.types.get("Null")?.to_owned();
        let name = formula.literals["lookup"]["name"].as_str().ok_or("projection has no name")?;
        let path = super::super::product::projection_path(&mut self.sets, &result, name, &null)?
            .ok_or_else(|| crate::CoreError::Invalid(format!("no metric {name} in scope")))?;
        let expression = Expr::Input(cell.clone());
        let (expression, returns) = super::super::product::project(
            &mut self.sets, expression, &result, &path, &null,
        )?;
        let nullable = !self.sets.disjoint(&returns, &null)?;
        properties.nullable = nullable;
        Completed::new(Value::Metric(MetricPlan {
            shape: crate::model::MetricShape::Scalar,
            source: Source::Input(cell.clone()),
            formula: expression.clone(), expression, properties, unique: false,
        }), StaticType::Metric(MetricType {
            domain, result: Type::capture(&self.sets, &returns)?,
        }))
    }
    pub(super) fn product(
        &mut self,
        formula: &CellFormula,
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
        let fields = formula.literals["values"]
            .as_array()
            .ok_or("product expects components")?;
        let mut values = Vec::new();
        let mut names = Vec::new();
        let mut parents = Vec::new();
        for field in fields {
            if formula.literals["named"] == true {
                names.push(
                    field["name"]
                        .as_str()
                        .ok_or("missing field name")?
                        .to_owned(),
                );
            }
            let literal = &field["value"];
            let value = if let Some(index) = literal["input"].as_u64() {
                let input = inputs.get(index as usize).ok_or("product lost an input")?;
                match (&input.value.value, &input.value.r#type) {
                    (Value::Metric(plan), StaticType::Metric(_)) => {
                        parents.push(ParentProperties {
                            shape: plan.shape,
                            nullable: plan.properties.nullable,
                            unused: plan.properties.unused,
                            unused_origins: plan.properties.unused_origins.clone(),
                        });
                        self.basic_input(input, fetch)?.value
                    }
                    (Value::Literal { .. }, StaticType::Literal(dtype)) => {
                        let returns = dtype.restore(&mut self.sets)?;
                        Operand {
                            expression: Argument::Cell(input.cell.clone()),
                            formula: Argument::Cell(input.cell.clone()),
                            dtype: returns.clone(),
                            temporal_type: returns.clone(),
                            inference_type: returns.clone(),
                            shape: crate::model::MetricShape::Scalar,
                            nullable: !self.sets.disjoint(&returns, self.types.get("Null")?)?,
                            source: Source::Unit,
                            source_key: Source::Unit.comparison_key()?,
                            parameter: false,
                            literal: true,
                            literal_integral: None,
                        }
                    }
                    _ => return Err("product requires scalar metrics".into()),
                }
            } else {
                let mut value = self.basic_literal(literal, None, &inputs)?.value;
                // Explicit literal types retain their declared carrier exactly,
                // as the ordinary literal adapter did before this port.
                if literal.get("dtype").is_some() && literal["kind"] != "nil" {
                    value.inference_type = value.dtype.clone();
                }
                value
            };
            values.push(value);
        }
        let pair = formula.operation == "pair";
        let result = super::super::product::apply(
            &mut self.sets,
            pair,
            (formula.literals["named"] == true).then_some(names.as_slice()),
            values,
        )?;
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
        let shape = if pair {
            crate::model::MetricShape::Pair
        } else {
            crate::model::MetricShape::Scalar
        };
        let properties = crate::metric_create::infer_properties(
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
                expression: expression(result.expression)?,
                formula: expression(result.formula)?,
                properties,
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: Type::capture(&self.sets, &result.returns)?,
            }),
        )
    }
}
