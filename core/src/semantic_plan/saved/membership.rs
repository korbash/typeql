//! Current immutable inputs adapt to the shared total-check kernel.
use super::*;
use crate::{
    formula::Metadata,
    semantic_plan::{membership as kernel, values::SetPlan},
    temporal::Builtins,
};
impl Evaluator {
    pub(super) fn range_contains(
        &mut self,
        window: &Input,
        arguments: &[serde_json::Value],
        inputs: &[Input],
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let [candidate] = arguments else { return Err("window:contains expects one value".into()) };
        let window_type = metric(window)?.1.result.restore(&mut self.sets)?;
        let candidate = if let Some(index) = candidate["input"].as_u64() {
            self.check_operand(inputs.get(index as usize).ok_or("missing window candidate")?, fetch)?
        } else {
            self.basic_literal(candidate, Some(&window_type), inputs)?.value
        };
        crate::metrics::require_scalar(candidate.shape, "window:contains")?;
        let candidate_type = crate::set_ops::nonnull(&mut self.sets, &candidate.dtype, self.types.get("Null")?)?;
        let window_type = crate::set_ops::nonnull(&mut self.sets, &window_type, self.types.get("Null")?)?;
        if !self.sets.subtype(&candidate_type, &window_type)? {
            return Err("window:contains expects a value of the parameter's temporal type".into());
        }
        let parameter = Expr::Input(Argument::Cell(window.cell.clone()));
        let expression = Expr::Node(Box::new(Expression::RangeContains {
            meta: Metadata::default(),
            parameter,
            value: Expr::Input(candidate.expression),
        }));
        self.complete_check(
            super::super::BinaryValue {
                formula: expression.clone(),
                expression,
                source: candidate.source,
                returns: self.types.get("Bool")?.into(),
                nullable: false,
            },
            inputs,
        )
    }

    pub(super) fn check_inputs(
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
    pub(super) fn check_operand(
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
        let (dtype, population) = self.membership_target(target, fetch)?;
        let output = kernel::apply(&mut self.sets, value, &dtype, population, &self.types)?;
        self.complete_check(output, &inputs)
    }
    pub(super) fn membership_target(
        &mut self, target: &Input,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<(String, Option<kernel::Population<Argument, Source, Source>>)> {
        let result = match (&target.value.value, &target.value.r#type) {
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
                    matches!(plan, SetPlan::Defined(_)) || resolved.dynamic_population(true)
                } else {
                    false
                };
                let population = source.as_ref().map(|_| kernel::Population {
                    target: key.clone(),
                    kind,
                    candidate: Expr::Input(Argument::Cell(target.cell.clone())),
                    source: Source::Input(target.cell.clone()),
                    dynamic,
                    parameter: false,
                });
                (key, population)
            }
            (Value::Metric(plan), StaticType::Metric(dtype)) => {
                crate::metrics::require_scalar(plan.shape, "is target")?;
                let result = dtype.result.restore(&mut self.sets)?;
                if super::super::values::is_parameter(&target.cell, fetch)? {
                    let kind = crate::semantics::storage_kind(&mut self.sets, &result)?;
                    return Ok((result.clone(), Some(kernel::Population {
                        target: result,
                        kind,
                        candidate: Expr::Input(Argument::Cell(target.cell.clone())),
                        source: Source::Unit,
                        dynamic: true,
                        parameter: true,
                    })));
                }
                if self.sets.subtype(&result, self.types.get("Null")?)? {
                    return Ok(("0".into(), None));
                }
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
                        parameter: false,
                    }),
                )
            }
            _ => return Err("is expects a value, dimension or type".into()),
        };
        Ok(result)
    }
    pub(super) fn membership_call(
        &mut self, formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, fetch)?;
        let receiver = self.check_operand(inputs.first().ok_or("is needs a receiver")?, fetch)?;
        let arguments = formula.literals["arguments"].as_array().ok_or("is needs arguments")?;
        fn flatten(argument: &serde_json::Value, out: &mut Vec<serde_json::Value>) -> Result<()> {
            if argument["kind"] == "table" {
                let entries = argument["entries"].as_object().ok_or("is expects a dense target list")?;
                for index in 1..=entries.len() {
                    let value = entries.get(&format!("n:{index}")).ok_or("is expects a dense target list")?;
                    if value["kind"] == "table" { return Err("is target lists cannot be nested".into()); }
                    out.push(value.clone());
                }
            } else { out.push(argument.clone()); }
            Ok(())
        }
        let mut arguments_flat = Vec::new();
        for argument in arguments { flatten(argument, &mut arguments_flat)?; }
        // No arguments denotes Null. An explicitly empty table denotes Empty.
        if arguments.is_empty() { arguments_flat.push(serde_json::json!({"kind":"nil","value":null})); }
        let mut targets = Vec::new();
        for argument in &arguments_flat {
            let index = argument["input"].as_u64().or_else(||argument["dimension"].as_u64());
            targets.push(if let Some(index) = index {
                self.membership_target(inputs.get(index as usize).ok_or("is lost a target input")?, fetch)?
            } else {
                let literal = self.basic_literal(argument, None, &inputs)?;
                let key = if let Some(index) = argument["dtype"]["input"].as_u64() {
                    let input = inputs.get(index as usize).ok_or("is lost a literal type")?;
                    let StaticType::Set(dtype) = &input.value.r#type else {return Err("is literal type must be a dimension".into());};
                    let dtype = dtype.restore(&mut self.sets)?;
                    let carrier = self.sets.carrier(&dtype)?;
                    crate::membership::literal(&mut self.sets, &argument["value"], &carrier)?
                } else { literal.value.inference_type };
                (key, None)
            });
        }
        let output = kernel::apply_many(&mut self.sets, receiver, targets, formula.literals["method"]=="is_not", &self.types)?;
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
}
