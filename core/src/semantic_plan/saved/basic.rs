//! Saved scalar operands adapt current immutable inputs into the shared kernel.
use super::*;
use crate::semantic_plan::basic as kernel;
use crate::temporal::Builtins;
impl Evaluator {
    pub(super) fn basic_input(
        &self,
        input: &Input,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<kernel::Input<Argument, Source, super::super::values::ResolvedSourceKey, CellId>>
    {
        if let (Value::Literal { expression }, StaticType::Literal(dtype)) = (&input.value.value, &input.value.r#type) {
            let scalar = crate::semantics::scalar(dtype, self.owned_builtins.require("Null")?, false)?;
            let arg = Argument::Cell(input.cell.clone());
            return Ok(kernel::Input {
                value: Operand {
                    expression: arg.clone(),
                    formula: arg,
                    dtype: scalar.dtype,
                    temporal_type: scalar.returns.clone(),
                    inference_type: scalar.returns,
                    shape: crate::model::MetricShape::Scalar,
                    nullable: scalar.nullable,
                    source: Source::Unit,
                    source_key: Source::Unit.comparison_key()?,
                    parameter: false,
                    literal: false,
                    literal_integral: None,
                },
                guards: kernel::Guards::default(),
                target: None,
                literal_value: match expression {
                    Expr::Node(node) => match node.as_ref() {
                        Expression::Literal { value, .. } => value.clone(),
                        _ => serde_json::Value::Null,
                    },
                    _ => serde_json::Value::Null,
                },
            });
        }
        let (plan, dtype) = metric(input)?;
        let returns = dtype.result.clone();
        let scalar = crate::semantics::scalar(

            &returns,
            self.owned_builtins.require("Null")?,
            false,
        )?;
        let resolved = super::super::values::resolve_source(&plan.source, &input.formula, |id| {
            let (formula, value) = fetch(id)?;
            value.validate_inputs(&formula)?;
            Ok((formula, value.value))
        })?;
        Ok(kernel::Input {
            value: Operand {
                expression: Argument::Cell(input.cell.clone()),
                formula: Argument::Cell(input.cell.clone()),
                dtype: scalar.dtype,
                temporal_type: returns.clone(),
                inference_type: returns,
                shape: plan.shape,
                nullable: plan.properties.nullable,
                source: Source::Input(input.cell.clone()),
                source_key: resolved.comparison_key()?,
                parameter: matches!(&plan.expression,Expr::Node(n) if matches!(n.as_ref(),Expression::Parameter{..})),
                literal: false,
                literal_integral: None,
            },
            guards: kernel::Guards::default(),
            target: Some(input.cell.clone()),
            literal_value: match &plan.expression {
                Expr::Node(n) => match n.as_ref() {
                    Expression::Literal { value, .. } => value.clone(),
                    _ => serde_json::Value::Null,
                },
                _ => serde_json::Value::Null,
            },
        })
    }
    pub(super) fn basic_literal(
        &mut self,
        literal: &serde_json::Value,
        expected: Option<&Type>,
    ) -> Result<kernel::Input<Argument, Source, super::super::values::ResolvedSourceKey, CellId>>
    {
        let kind = LiteralKind::parse(literal["kind"].as_str().unwrap_or(""))?;
        let plan = super::super::literal(

            kind,
            &literal["value"],
            expected,
            &self.owned_builtins,
            false,
        )?;
        let carrier = self.owned_builtins.require(kind.builtin())?;
        let inference_type = if matches!(kind, LiteralKind::Null) {
            carrier.clone()
        } else {
            carrier.literal(&literal["value"])?
        };
        let arg = Argument::Literal(plan.plan);
        Ok(kernel::Input {
            value: Operand {
                expression: arg.clone(),
                formula: arg,
                dtype: plan.dtype,
                temporal_type: inference_type.clone(),
                inference_type,
                shape: crate::model::MetricShape::Scalar,
                nullable: plan.nullable,
                source: Source::Unit,
                source_key: Source::Unit.comparison_key()?,
                parameter: false,
                literal: true,
                literal_integral: None,
            },
            guards: kernel::Guards::default(),
            target: None,
            literal_value: literal["value"].clone(),
        })
    }
    pub(super) fn basic(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let operation_is_literal = formula.literals["method"] == "literal";
        let mut inputs = Vec::new();
        for input in &formula.inputs {
            let CellInput::Cell(cell) = input else {
                continue;
            };
            let (formula, value) = fetch(cell)?;
            value.validate_inputs(&formula)?;
            if let Value::Error(cause) = &value.value {
                if operation_is_literal && formula.operation == "typed-literal" && cause.starts_with("invalid literal for ") {
                    return Err(format!("literal does not belong to the declared dimension: {cause}").into());
                }
                return Completed::new(Value::Error(cause.clone()), StaticType::Error);
            }
            inputs.push(Input {
                cell: cell.clone(),
                formula,
                value,
            });
        }
        if formula.operation=="call" && formula.literals["method"].as_str().is_none() && formula.literals["builtin"].as_str().is_none() {
            return Err("metric call has been removed; apply metrics through receiver.name".into());
        }
        let first = inputs.first().ok_or("scalar operation requires a metric")?;
        if operation_is_literal || formula.literals["method"] == "as_type" {
            return self.explicit_value(first, inputs.get(1), operation_is_literal);
        }
        if formula.literals["method"]=="filter" {
            if let StaticType::Set(domain)=&first.value.r#type {
                let arguments=formula.literals["arguments"].as_array().ok_or("filter requires one predicate")?;
                if arguments.len()!=1 {return Err("filter requires one predicate".into());}
                let index=arguments[0]["input"].as_u64().ok_or("filter requires a symbolic predicate")? as usize;
                let predicate=inputs.get(index).ok_or("filter lost its predicate")?;
                let (_,dtype)=metric(predicate)?;
                let key = &dtype.result;
                let boolean=self.owned_builtins.require("Bool")?;let null=self.owned_builtins.require("Null")?;
                let accepted = boolean.union(null)?;
                if !key.subtype(&accepted)? {return Err("filter predicate must be boolean".into());}
                return Completed::new(Value::Set{plan:super::super::values::SetPlan::Static(domain.clone()),source:Some(Source::Filter{input:Box::new(Source::Input(first.cell.clone())),predicate:Expr::Input(predicate.cell.clone())})},StaticType::Set(domain.clone()));
            }
        }
        let mut receiver = self.basic_input(first, fetch)?;
        let kind = receiver.value.dtype.storage_kind()?;
        let mut arguments = formula.literals["arguments"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let method = formula.literals["method"].as_str();
        if method == Some("contains")
            && matches!(kind.as_str(), "date" | "datetime" | "time")
            && super::super::values::is_parameter(&first.cell, &mut *fetch)?
        {
            return self.range_contains(first, &arguments, &inputs, fetch);
        }
        let operation = if formula.operation == "unary" {
            kernel::Operation::Unary(
                serde_json::from_value(formula.literals.clone())
                    .map_err(|_| "invalid unary operator")?,
            )
        } else if method.is_some_and(super::super::dates::is_method) {
            kernel::Operation::Date(super::super::dates::decode(method.unwrap(),&kind,&mut arguments)?)
        } else if let Some(method) = method {
            let descriptor = kernel::method(method, &kind, arguments.len()).ok_or_else(|| {
                crate::CoreError::Internal(format!("saved call method {method} has no evaluator"))
            })?;
            if descriptor.default_zero && arguments.is_empty() {
                arguments = vec![serde_json::json!({"kind":"number","value":0})];
            }
            descriptor.operation
        } else {
            return Err(crate::CoreError::Internal(
                "saved builtin call has no evaluator".into(),
            ));
        };
        // The ordinary method adapter anchors a unit receiver on its first
        // non-unit argument before performing source compatibility checks.
        for argument in &arguments {
            if let Some(index) = argument["input"].as_u64() {
                let peer = self.basic_input(
                    inputs
                        .get(index as usize)
                        .ok_or("call lost a metric input")?,
                    fetch,
                )?;
                if receiver.value.source_key == Source::Unit.comparison_key()?
                    && peer.value.source_key != Source::Unit.comparison_key()?
                {
                    receiver.value.source = peer.value.source;
                    receiver.value.source_key = peer.value.source_key;
                    break;
                }
            }
        }
        let mut operands: Vec<kernel::Input<Argument, Source, super::super::values::ResolvedSourceKey, CellId>> = Vec::new();
        for (position, argument) in arguments.iter().enumerate() {
            let expected = kernel::argument_type(
                &operation, &receiver.value.dtype, position,
                operands.first().map(|p| &p.value.dtype), &self.owned_builtins,
            )?;
            operands.push(if let Some(index) = argument["input"].as_u64() {
                self.basic_input(
                    inputs
                        .get(index as usize)
                        .ok_or("call lost a metric input")?,
                    fetch,
                )?
            } else {
                self.basic_literal(argument, expected.as_ref())?
            });
        }
        let precision = operands.first().and_then(|operand| operand.literal_value.as_f64());
        let mut output: kernel::Output<_, _, Source, Source, _> = kernel::apply(

            &operation,
            receiver,
            operands,
            &self.owned_builtins,
            method.map(|name| kernel::Public {
                name,
                precision,
            }),
        )?;
        if matches!(operation, kernel::Operation::Coalesce | kernel::Operation::Choose) {
            let initial = crate::semantics::scalar(

                &output.value.returns,
                self.owned_builtins.require("Null")?,
                output.value.nullable,
            )?
            .returns;
            let plan = expression(output.value.formula.clone())?;
            output.value.returns = self.infer_formula(&plan, &initial, fetch)?;
            output.value.nullable = !output.value.returns.disjoint(self.owned_builtins.require("Null")?)?;
        }
        let result = output.value.returns;
        let scalar = crate::semantics::scalar(

            &result,
            self.owned_builtins.require("Null")?,
            output.value.nullable,
        )?;
        let domain = match &output.value.source {
            Source::Input(id) => metric(
                inputs
                    .iter()
                    .find(|input| input.cell == *id)
                    .ok_or("call source is not an input")?,
            )?
            .1
            .domain
            .clone(),
            Source::Unit => metric(first)?.1.domain.clone(),
            _ => {
                return Err(crate::CoreError::Internal(
                    "scalar kernel produced an undeclared source".into(),
                ))
            }
        };
        let parents = inputs
            .iter()
            .filter_map(|input| {
                metric(input)
                    .ok()
                    .map(|(plan, _)| crate::metric_properties::ParentProperties {
                        shape: plan.shape,
                        nullable: plan.properties.nullable,
                        unused: plan.properties.unused,
                        unused_origins: plan.properties.unused_origins.clone(),
                    })
            })
            .collect::<Vec<_>>();
        let properties = crate::metric_properties::infer_properties(
            crate::metric_properties::PropertyDeclaration {
                shape: crate::model::MetricShape::Scalar,
                nullable: Some(scalar.nullable),
                explicit_returns: false,
                unused: false,
                unused_origins: None,
                name: None,
            },
            &parents,
        );
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: output.value.source,
                expression: expression(output.value.expression)?,
                formula: expression(output.value.formula)?,
                properties,
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: scalar.returns,
            }),
        )
    }

    fn explicit_value(&self, receiver: &Input, input: Option<&Input>, literal: bool) -> Result<Completed> {
        let (plan, dtype) = metric(receiver)?;
        crate::metrics::require_scalar(plan.shape, "explicit scalar value")?;
        let null = self.owned_builtins.require("Null")?;
        let (expression, result) = if literal {
            let input = input.ok_or("literal expects a scalar value")?;
            let StaticType::Literal(returns) = &input.value.r#type else {
                return Err("literal expects a scalar value".into());
            };
            (Expr::Input(input.cell.clone()), returns.clone())
        } else {
            let Some(StaticType::Set(target)) = input.map(|input| &input.value.r#type) else {
                return Err("as_type expects a dimension".into());
            };
            let source = dtype.result.without_null(null)?;
            if !source.subtype(target)? {
                let name = target.node().name.clone();
                let name = if name.is_empty() { "type" } else { &name };
                return Err(format!("as_type cannot prove {name}; use a conversion or rounding operation").into());
            }
            let target = target.without_null(null)?;
            let mut expression = Expr::Input(receiver.cell.clone());
            let time = Type::builtin(super::super::identity::BuiltinKind::Time);
            if !source.is_empty()? && target.subtype(&time)? {
                let day = self.owned_builtins.require("Day")?;
                if source.subtype(day)? && !target.subtype(day)? {
                    expression = expression.instant(true);
                }
            }
            let result = if source.is_empty()? {
                null.clone()
            } else if plan.properties.nullable {
                target.union(null)?
            } else {
                target
            };
            (expression, result)
        };
        let mut properties = plan.properties.clone();
        properties.nullable = !result.disjoint(null)?;
        Completed::new(Value::Metric(MetricPlan {
            shape: plan.shape,
            source: Source::Input(receiver.cell.clone()),
            expression: expression.clone(),
            formula: expression,
            properties,
            unique: !literal && plan.unique,
        }), StaticType::Metric(MetricType { domain: dtype.domain.clone(), result }))
    }
}
