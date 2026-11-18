//! Saved scalar operands adapt current immutable inputs into the shared kernel.
use super::*;
use crate::semantic_plan::basic as kernel;
use crate::temporal::Builtins;
impl Evaluator {
    pub(super) fn basic_input(
        &mut self,
        input: &Input,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<kernel::Input<Argument, Source, super::super::values::ResolvedSourceKey, CellId>>
    {
        let (plan, dtype) = metric(input)?;
        let returns = dtype.result.restore(&mut self.sets)?;
        let scalar = crate::semantics::scalar_type(
            &mut self.sets,
            &returns,
            self.types.get("Null")?,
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
        expected: Option<&str>,
        inputs: &[Input],
    ) -> Result<kernel::Input<Argument, Source, super::super::values::ResolvedSourceKey, CellId>>
    {
        let kind = LiteralKind::parse(literal["kind"].as_str().unwrap_or(""))?;
        let explicit = literal
            .get("dtype")
            .map(|dtype| {
                let index = dtype["input"]
                    .as_u64()
                    .ok_or("typed literal has no type input")? as usize;
                let input = inputs
                    .get(index)
                    .ok_or("typed literal lost its type input")?;
                let StaticType::Set(dtype) = &input.value.r#type else {
                    return Err("literal type input is not a set".into());
                };
                dtype.restore(&mut self.sets)
            })
            .transpose()?;
        let plan = super::super::literal(
            &mut self.sets,
            kind,
            &literal["value"],
            explicit.as_deref().or(expected),
            &self.types,
            false,
        )?;
        if let Some(explicit) = &explicit {
            if !matches!(kind, LiteralKind::Null)
                && !crate::membership::accepts(
                    &mut self.sets,
                    explicit,
                    &literal["value"],
                    &self.types,
                )?
            {
                return Err("literal does not belong to the declared dimension".into());
            }
        }
        let carrier = self.types.get(kind.builtin())?;
        let inference_type = if matches!(kind, LiteralKind::Null) {
            carrier.into()
        } else {
            crate::membership::literal(&mut self.sets, &literal["value"], carrier)?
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
        if formula.operation=="call" && formula.literals["method"].as_str().is_none() && formula.literals["builtin"].as_str().is_none() {
            return Err("metric call has been removed; apply metrics through receiver.name".into());
        }
        let first = inputs.first().ok_or("scalar operation requires a metric")?;
        if formula.literals["method"]=="filter" {
            if let StaticType::Set(domain)=&first.value.r#type {
                let arguments=formula.literals["arguments"].as_array().ok_or("filter requires one predicate")?;
                if arguments.len()!=1 {return Err("filter requires one predicate".into());}
                let index=arguments[0]["input"].as_u64().ok_or("filter requires a symbolic predicate")? as usize;
                let predicate=inputs.get(index).ok_or("filter lost its predicate")?;
                let (_,dtype)=metric(predicate)?;
                let key=dtype.result.restore(&mut self.sets)?;
                let boolean=self.types.get("Bool")?;let null=self.types.get("Null")?;
                let accepted=self.sets.combine("union",boolean,null)?;
                if !self.sets.subtype(&key,&accepted)? {return Err("filter predicate must be boolean".into());}
                return Completed::new(Value::Set{plan:super::super::values::SetPlan::Static(domain.clone()),source:Some(Source::Filter{input:Box::new(Source::Input(first.cell.clone())),predicate:Expr::Input(predicate.cell.clone())})},StaticType::Set(domain.clone()));
            }
        }
        let mut receiver = self.basic_input(first, fetch)?;
        let kind = crate::semantics::storage_kind(&mut self.sets, &receiver.value.dtype)?;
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
                &mut self.sets, &operation, &receiver.value.dtype, position,
                operands.first().map(|p| p.value.dtype.as_str()), &self.types,
            )?;
            operands.push(if let Some(index) = argument["input"].as_u64() {
                self.basic_input(
                    inputs
                        .get(index as usize)
                        .ok_or("call lost a metric input")?,
                    fetch,
                )?
            } else {
                self.basic_literal(argument, expected.as_deref(), &inputs)?
            });
        }
        let mut output: kernel::Output<_, _, Source, Source, _> = kernel::apply(
            &mut self.sets,
            &operation,
            receiver,
            operands,
            &self.types,
            method.map(|name| kernel::Public {
                name,
                precision: arguments.first().and_then(|v| v["value"].as_f64()),
            }),
        )?;
        if matches!(operation, kernel::Operation::Coalesce | kernel::Operation::Choose) {
            let initial = crate::semantics::scalar_type(
                &mut self.sets,
                &output.value.returns,
                self.types.get("Null")?,
                output.value.nullable,
            )?
            .returns;
            let plan = expression(output.value.formula.clone())?;
            output.value.returns = self.infer_formula(&plan, &initial, fetch)?;
            output.value.nullable = !self
                .sets
                .disjoint(&output.value.returns, self.types.get("Null")?)?;
        }
        let result = output.value.returns;
        let scalar = crate::semantics::scalar_type(
            &mut self.sets,
            &result,
            self.types.get("Null")?,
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
                    .map(|(plan, _)| crate::metric_create::ParentProperties {
                        shape: plan.shape,
                        nullable: plan.properties.nullable,
                        unused: plan.properties.unused,
                        unused_origins: plan.properties.unused_origins.clone(),
                    })
            })
            .collect::<Vec<_>>();
        let properties = crate::metric_create::infer_properties(
            crate::metric_create::PropertyDeclaration {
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
                result: Type::capture(&self.sets, &scalar.returns)?,
            }),
        )
    }
}
