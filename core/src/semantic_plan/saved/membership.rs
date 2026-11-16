//! Current immutable inputs adapt to the shared total-check kernel.
use super::*;
use crate::{
    formula::Metadata,
    semantic_plan::{membership as kernel, values::SetPlan},
    temporal::Builtins,
};
impl Evaluator {
    fn check_inputs(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Vec<Input>> {
        let mut inputs = Vec::new();
        for input in &formula.inputs {
            if let CellInput::Cell(cell) = input {
                let (formula, value) = fetch(cell)?;
                value.validate_inputs(&formula)?;
                if let Value::Error(cause) = &value.value {
                    return Err(cause.clone().into());
                }
                inputs.push(Input {
                    cell: cell.clone(),
                    formula,
                    value,
                });
            }
        }
        Ok(inputs)
    }
    fn check_operand(
        &mut self,
        input: &Input,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Operand<Argument, Source, super::super::values::ResolvedSourceKey>> {
        if matches!(input.value.r#type, StaticType::Metric(_)) {
            let mut value = self.basic_input(input, fetch)?.value;
            value.parameter = super::super::values::is_parameter(&input.cell, fetch)?;
            return Ok(value);
        }
        match (&input.value.value, &input.value.r#type) {
            (
                Value::Set {
                    source: Some(_), ..
                },
                StaticType::Set(_),
            ) => {
                let mut value = self.aggregate_input(input, fetch)?;
                value.shape = crate::model::MetricShape::Scalar;
                Ok(value)
            }
            (Value::Literal { .. }, StaticType::Literal(dtype)) => {
                let dtype = dtype.restore(&mut self.sets)?;
                Ok(Operand {
                    expression: Argument::Cell(input.cell.clone()),
                    formula: Argument::Cell(input.cell.clone()),
                    dtype: dtype.clone(),
                    temporal_type: dtype.clone(),
                    inference_type: dtype.clone(),
                    shape: crate::model::MetricShape::Scalar,
                    nullable: !self.sets.disjoint(&dtype, self.types.get("Null")?)?,
                    source: Source::Unit,
                    source_key: Source::Unit.comparison_key()?,
                    parameter: false,
                    literal: true,
                    literal_integral: None,
                })
            }
            _ => Err("contains expects a scalar value or a dimension with a logical source".into()),
        }
    }
    fn complete_check(
        &mut self,
        output: super::super::BinaryValue<Argument, Source, Source, Source>,
        inputs: &[Input],
    ) -> Result<Completed> {
        let domain = match &output.source {
            Source::Input(id) => match &inputs
                .iter()
                .find(|i| &i.cell == id)
                .ok_or("check source is not an input")?
                .value
                .r#type
            {
                StaticType::Metric(dtype) => dtype.domain.clone(),
                StaticType::Set(dtype) => dtype.clone(),
                _ => return Err("check source has no domain".into()),
            },
            Source::Unit => Type::Base(super::super::identity::BaseIdentity::Builtin(
                super::super::identity::BuiltinKind::Unit,
            )),
            _ => {
                return Err(crate::CoreError::Internal(
                    "check produced an undeclared source".into(),
                ))
            }
        };
        let parents = inputs
            .iter()
            .filter_map(|input| {
                metric(input)
                    .ok()
                    .map(|(plan, _)| crate::metric_create::ParentProperties {
                        shape: plan.shape,
                        nullable: plan.properties.nullable,
                        unused: plan.properties.unused,
                        unused_origins: plan.properties.unused_origins.clone(),
                    })
            })
            .collect::<Vec<_>>();
        let mut properties = crate::metric_create::infer_properties(
            crate::metric_create::PropertyDeclaration {
                shape: crate::model::MetricShape::Scalar,
                nullable: Some(output.nullable),
                explicit_returns: true,
                unused: false,
                unused_origins: None,
                name: None,
            },
            &parents,
        );
        properties.nullable = output.nullable;
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: output.source,
                expression: expression(output.expression)?,
                formula: expression(output.formula)?,
                properties,
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: Type::capture(&self.sets, &output.returns)?,
            }),
        )
    }
    pub(super) fn membership(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, fetch)?;
        if inputs.len() != 2 {
            return Err("contains expects a value and target dimension".into());
        }
        let value = self.check_operand(&inputs[0], fetch)?;
        let target = &inputs[1];
        let (dtype, population) = match (&target.value.value, &target.value.r#type) {
            (Value::Set { plan, source }, StaticType::Set(dtype)) => {
                let key = dtype.restore(&mut self.sets)?;
                let kind = crate::semantics::storage_kind(&mut self.sets, &key)?;
                let dynamic = if let Some(source) = source {
                    let resolved =
                        super::super::values::resolve_source(source, &target.formula, |id| {
                            let (formula, value) = fetch(id)?;
                            value.validate_inputs(&formula)?;
                            Ok((formula, value.value))
                        })?;
                    matches!(plan, SetPlan::Defined(_))
                        || matches!(resolved, Source::Filter { .. } | Source::Group { .. })
                } else {
                    false
                };
                let population = source.as_ref().map(|_| kernel::Population {
                    target: key.clone(),
                    kind,
                    candidate: Expr::Input(Argument::Cell(target.cell.clone())),
                    source: Source::Input(target.cell.clone()),
                    dynamic,
                });
                (key, population)
            }
            (Value::Metric(plan), StaticType::Metric(dtype)) => {
                crate::metrics::require_scalar(plan.shape, "contains target")?;
                let key = dtype.domain.restore(&mut self.sets)?;
                let kind = crate::semantics::storage_kind(&mut self.sets, &key)?;
                let source = Source::Input(target.cell.clone());
                let predicate = Expr::Node(Box::new(Expression::NullCheck {
                    meta: Metadata {
                        negated: Some(true),
                        ..Default::default()
                    },
                    value: Expr::Input(target.cell.clone()),
                }));
                let candidate = Expr::Node(Box::new(Expression::Field {
                    meta: Metadata::default(),
                    plan: source.clone(),
                    name: "__typeql_fact_identity".into(),
                }));
                (
                    key.clone(),
                    Some(kernel::Population {
                        target: key,
                        kind,
                        candidate,
                        source: Source::Filter {
                            input: Box::new(source),
                            predicate,
                        },
                        dynamic: true,
                    }),
                )
            }
            _ => return Err("contains expects a dimension".into()),
        };
        let output = kernel::apply(&mut self.sets, value, &dtype, population, &self.types)?;
        self.complete_check(output, &inputs)
    }
    pub(super) fn parameter(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, fetch)?;
        let first = inputs.first().ok_or("parameter needs a receiver")?;
        let (dtype, source) = match &first.value.r#type {
            StaticType::Set(dtype) => (dtype.restore(&mut self.sets)?, Source::Unit),
            StaticType::Metric(dtype) => (
                dtype.result.restore(&mut self.sets)?,
                Source::Input(first.cell.clone()),
            ),
            _ => return Err("parameter requires a dimension or metric".into()),
        };
        let arguments = formula.literals["arguments"]
            .as_array()
            .ok_or("parameter needs arguments")?;
        if arguments.len() != 2 {
            return Err("parameter expects a name and description".into());
        }
        let name = arguments[0]["value"]
            .as_str()
            .ok_or("parameter name must be a SQL identifier")?;
        let description = arguments[1]["value"]
            .as_str()
            .ok_or("parameter description must be a non-empty string")?;
        let scalar =
            crate::semantics::scalar_type(&mut self.sets, &dtype, self.types.get("Null")?, false)?;
        let named = self
            .types
            .0
            .iter()
            .find(|(_, t)| **t == scalar.dtype)
            .map(|(name, _)| name.clone());
        let value_type = match named {
            Some(name) => name,
            None => match Type::capture(&self.sets, &scalar.dtype)? {
                Type::Base(super::super::identity::BaseIdentity::Declared(declaration))
                | Type::OpaqueSubset { declaration, .. } => declaration.name,
                _ => {
                    match crate::semantics::storage_kind(&mut self.sets, &scalar.dtype)?.as_str() {
                        "number" => "Number",
                        "boolean" => "Bool",
                        "string" => "String",
                        "datetime" => "Time",
                        "date" => "Date",
                        "time" => "TimeOfDay",
                        "null" => "Null",
                        _ => return Err("parameter requires a scalar type".into()),
                    }
                    .into()
                }
            },
        };
        let value_type = if scalar.nullable && value_type != "Null" {
            format!("{value_type} | Null")
        } else {
            value_type
        };
        let expression = kernel::parameter(name, description, &value_type)?;
        let nullable = scalar.nullable;
        self.complete_check(
            super::super::BinaryValue {
                formula: expression.clone(),
                expression,
                source,
                returns: dtype,
                nullable,
            },
            &inputs,
        )
    }
    pub(super) fn range_call(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<bool> {
        let cell = formula
            .inputs
            .iter()
            .find_map(|input| {
                if let CellInput::Cell(cell) = input {
                    Some(cell)
                } else {
                    None
                }
            })
            .ok_or("contains needs a receiver")?;
        let value = fetch(cell)?.1;
        Ok(match value.r#type {
            StaticType::Metric(dtype) => {
                let result = dtype.result.restore(&mut self.sets)?;
                crate::semantics::storage_kind(&mut self.sets, &result)? != "string"
            }
            _ => true,
        })
    }
    pub(super) fn range_contains(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, fetch)?;
        let first = inputs
            .first()
            .ok_or("temporal contains needs a parameter")?;
        let parameter = self.check_operand(first, fetch)?;
        let arguments = formula.literals["arguments"]
            .as_array()
            .ok_or("temporal contains needs a candidate")?;
        if arguments.len() != 1 {
            return Err("temporal contains expects one candidate".into());
        }
        let argument = &arguments[0];
        let candidate = if let Some(index) = argument["input"].as_u64() {
            self.check_operand(
                inputs
                    .get(index as usize)
                    .ok_or("temporal contains lost a candidate")?,
                fetch,
            )?
        } else {
            self.basic_literal(argument, None, &inputs)?.value
        };
        let output = kernel::range(&mut self.sets, parameter, candidate, &self.types)?;
        self.complete_check(output, &inputs)
    }
}
