//! Decode immutable call inputs; all aggregate typing and grouping is in the kernel.
use super::*;
use crate::semantic_plan::aggregate as kernel;
use crate::temporal::Builtins;
impl Evaluator {
    pub(super) fn cube(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, fetch)?;
        if formula.operation == "cube-population" {
            let keys = self.group_keys(&inputs, Some(&formula.literals["by"]), fetch)?;
            let first = keys.first().ok_or("cube requires named axes")?;
            let Expr::Input(Argument::Cell(first_id)) = &first.expression else {
                return Err("cube requires named scalar axes".into());
            };
            let source_key = first.source_key.clone();
            let input = Source::Input(first_id.clone());
            let (dtype, group) = kernel::group(&mut self.sets, input, &source_key, keys, &self.types)?;
            let dtype = Type::capture(&self.sets, &dtype)?;
            if !matches!(dtype, Type::Cube(_)) {
                return Err("cube requires named axes".into());
            }
            return Completed::new(Value::Set {
                plan: super::super::values::SetPlan::Static(dtype.clone()),
                source: Some(group_source(group)?),
            }, StaticType::Set(dtype));
        }
        let [input] = inputs.as_slice() else { return Err("cube builder expects one receiver".into()); };
        if matches!(formula.operation.as_str(), "cube-axis" | "cube-level") {
            let StaticType::Set(domain @ Type::Cube(schema)) = &input.value.r#type else {
                return Err("axis requires a cube row dimension".into());
            };
            let source = Source::Nominal { domain: domain.clone() };
            let identity = Expr::Node(Box::new(Expression::Field {
                meta: Default::default(), plan: source.clone(), name: "__typeql_fact_identity".into(),
            }));
            let literal = |value: serde_json::Value| Expr::Node(Box::new(Expression::Literal {
                meta: Default::default(), value,
            }));
            let role_fact = |index: usize| Expr::call("tuple_element_any", vec![identity.clone(), literal((index + 1).into())]);
            let when_present = |index, value| {
                let bit = Expr::call("tuple_element_number", vec![role_fact(index), literal(0.into())]);
                Expr::Node(Box::new(Expression::Case {
                    meta: Default::default(),
                    branches: vec![crate::formula::Branch {
                        when: Expr::Node(Box::new(Expression::Compare {
                            meta: Default::default(), operator: Operator::Equal, left: bit, right: literal(0.into()),
                        })),
                        then_value: value,
                    }],
                    default: Expr::Node(Box::new(Expression::Null { meta: Default::default() })),
                }))
            };
            let (expression, result, nullable) = if formula.operation == "cube-axis" {
                let role = formula.literals.as_str().ok_or("cube axis expects a role")?;
                let index = schema.roles.keys().position(|name| name == role).ok_or("unknown cube role")?;
                let axis = &schema.roles[role];
                let kind = axis.dtype.storage_kind()?;
                let value = Expr::call(&format!("tuple_element_{kind}"), vec![role_fact(index), literal(1.into())]);
                if axis.rolled {
                    let axis = axis.dtype.restore(&mut self.sets)?;
                    let axis = self.sets.combine("union", &axis, self.types.get("Null")?)?;
                    (when_present(index, value), Type::capture(&self.sets, &axis)?, true)
                } else {
                    (value, axis.dtype.clone(), false)
                }
            } else {
                let roles = schema.roles.iter().map(|(role, axis)| (role.clone(), axis.rolled)).collect();
                let included = schema.roles.iter().enumerate().map(|(index, (role, axis))| {
                    let value = literal(role.clone().into());
                    if axis.rolled { when_present(index, value) } else { value }
                }).collect();
                (Expr::call("compact_tuple", included), Type::CubeLevel(Some(roles)), false)
            };
            return Completed::new(Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source, expression: expression.clone(), formula: expression,
                properties: crate::metric_create::Properties {
                    nullable, unused: false, unused_origins: None,
                },
                unique: false,
            }), StaticType::Metric(MetricType { domain: domain.clone(), result }));
        }
        let (plan, dtype) = metric(input)?;
        let Type::Cube(schema) = &dtype.domain else {
            return Err("cube result requires a metric on cube rows".into());
        };
        let present = serde_json::from_value::<std::collections::BTreeSet<String>>(formula.literals.clone())
            .map_err(|_| crate::CoreError::Invalid("cube level expects selected roles".into()))?;
        if present.iter().any(|role| !schema.roles.contains_key(role)) {
            return Err("cube level contains an unknown role".into());
        }
        let mut axes = Vec::new();
        for (role, axis) in &schema.roles {
            if present.contains(role) {
                axes.push(axis.dtype.restore(&mut self.sets)?);
            } else if !axis.rolled {
                return Err("cube level must include all fixed roles".into());
            }
        }
        let domain = kernel::domain(&mut self.sets, axes, &self.types)?;
        let source = Source::CubeLevel { metric: input.cell.clone(), present };
        let expression = Expr::Node(Box::new(Expression::Field {
            meta: Default::default(), plan: source.clone(), name: kernel::LEVEL_VALUE.into(),
        }));
        Completed::new(Value::Metric(MetricPlan {
            source, expression: expression.clone(), formula: expression,
            ..plan.clone()
        }), StaticType::Metric(MetricType {
            domain: Type::capture(&self.sets, &domain)?,
            result: dtype.result.clone(),
        }))
    }

    pub(super) fn cube_key(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        if !formula.literals["arguments"].as_array().is_some_and(Vec::is_empty) {
            return Err("cube expects no arguments".into());
        }
        let inputs = self.check_inputs(formula, fetch)?;
        let input = inputs.first().ok_or("cube expects a key metric")?;
        let (plan, dtype) = metric(input)?;
        crate::metrics::require_scalar(plan.shape, "cube")?;
        let expression = Expr::Node(Box::new(Expression::Cube {
            meta: Default::default(),
            value: Expr::Input(input.cell.clone()),
        }));
        Completed::new(Value::Metric(MetricPlan {
            source: Source::Input(input.cell.clone()),
            expression: expression.clone(),
            formula: expression,
            ..plan.clone()
        }), StaticType::Metric(dtype.clone()))
    }

    pub(super) fn aggregate(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, fetch)?;
        let first = inputs
            .first()
            .ok_or("aggregate requires a metric or dimension")?;
        let receiver = self.aggregate_input(first, fetch)?;
        let arguments = formula.literals["arguments"]
            .as_array()
            .ok_or("missing aggregate arguments")?;
        if arguments.len() > 1 {
            return Err("aggregation expects one options table".into());
        }
        let options = arguments.first();
        if options.is_some_and(|v| v["kind"] != "table" && v["kind"] != "nil") {
            return Err("aggregation expects an options table".into());
        }
        let keys = self.group_keys(&inputs, options.map(|v| &v["entries"]["s:by"]), fetch)?;
        let output = kernel::apply::<_, Source, _, _>(
            &mut self.sets,
            formula.literals["method"]
                .as_str()
                .ok_or("missing aggregate")?,
            receiver,
            keys,
            &self.types,
        )?;
        let source = group_source(output.group)?;
        let scalar = crate::semantics::scalar_type(
            &mut self.sets,
            &output.returns,
            self.types.get("Null")?,
            output.nullable,
        )?;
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
                source,
                expression: expression(output.expression)?,
                formula: expression(output.formula)?,
                properties,
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain: Type::capture(&self.sets, &output.domain)?,
                result: Type::capture(&self.sets, &scalar.returns)?,
            }),
        )
    }
    fn group_keys(
        &mut self,
        inputs: &[Input],
        by: Option<&serde_json::Value>,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Vec<kernel::Key<Argument, Source, Source, super::super::values::ResolvedSourceKey>>> {
        let mut indexes = Vec::new();
        kernel::arguments(by, &mut indexes)?;
        let mut keys = Vec::new();
        for (role, index) in indexes {
            let input = inputs.get(index).ok_or("aggregation lost a key input")?;
            let mut key = self.aggregate_input(input, fetch)?;
            if matches!(input.value.r#type, StaticType::Set(_)) {
                key.shape = crate::model::MetricShape::Scalar;
            }
            if key.shape == crate::model::MetricShape::Pair {
                if role.is_some() { return Err("a cube role requires one scalar key metric".into()); }
                let (_, dtype) = metric(input)?;
                let values = super::super::values::pair_components(&input.cell, &mut *fetch)?;
                let result = dtype.result.restore(&mut self.sets)?;
                let types = super::super::product::component_types(&self.sets, &result, values.len())?;
                for (index, (dtype, (_, _, expression))) in types.into_iter().zip(values).enumerate() {
                    let nullable = !self.sets.disjoint(&dtype, self.types.get("Null")?)?;
                    keys.push(kernel::Key {
                        expression: Expr::PairElement { input: Argument::Cell(input.cell.clone()), index },
                        dtype, shape: crate::model::MetricShape::Scalar, nullable,
                        source_key: key.source_key.clone(),
                        role: None, rolled: cube_marker(&expression, fetch)?,
                    });
                }
            } else {
                keys.push(kernel::Key {
                    expression: Expr::Input(Argument::Cell(input.cell.clone())),
                    dtype: key.inference_type,
                    shape: key.shape,
                    nullable: key.nullable,
                    source_key: key.source_key,
                    role,
                    rolled: match &input.value.value {
                        Value::Metric(plan) => cube_marker(&plan.expression, fetch)?,
                        _ => false,
                    },
                });
            }
        }
        Ok(keys)
    }
    pub(super) fn aggregate_input(
        &mut self,
        input: &Input,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Operand<Argument, Source, super::super::values::ResolvedSourceKey>> {
        Ok(match (&input.value.value, &input.value.r#type) {
            (Value::Metric(_), StaticType::Metric(_)) => self.basic_input(input, fetch)?.value,
            (
                Value::Set {
                    source: Some(source),
                    ..
                },
                StaticType::Set(dtype),
            ) => {
                let dtype = dtype.restore(&mut self.sets)?;
                let resolved =
                    super::super::values::resolve_source(source, &input.formula, |id| {
                        let (formula, value) = fetch(id)?;
                        value.validate_inputs(&formula)?;
                        Ok((formula, value.value))
                    })?;
                Operand {
                    expression: Argument::Cell(input.cell.clone()),
                    formula: Argument::Cell(input.cell.clone()),
                    dtype: dtype.clone(),
                    temporal_type: dtype.clone(),
                    inference_type: dtype,
                    shape: crate::model::MetricShape::Row,
                    nullable: false,
                    source: Source::Input(input.cell.clone()),
                    source_key: resolved.comparison_key()?,
                    parameter: false,
                    literal: false,
                    literal_integral: None,
                }
            }
            _ => return Err("aggregate requires a metric or dimension".into()),
        })
    }
}

fn group_source(group: kernel::Group<Argument, Source, Source>) -> Result<Source> {
    let source = match group.filter {
        Some(predicate) => Source::Filter { input: Box::new(group.input), predicate: expression(predicate)? },
        None => group.input,
    };
    let input = Box::new(source);
    let dimensions = group.dimensions.into_iter().map(expression).collect::<Result<_>>()?;
    Ok(match group.cube {
        Some(schema) => Source::Cube { input, axes: dimensions, schema },
        None => Source::Group { input, dimensions },
    })
}

fn cube_marker(
    expression: &ExpressionPlan,
    fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
) -> Result<bool> {
    match expression {
        Expr::Node(node) => Ok(matches!(node.as_ref(), Expression::Cube { .. })),
        Expr::Input(id) => {
            let (formula, result) = fetch(id)?;
            result.validate_inputs(&formula)?;
            match result.value {
                Value::Metric(plan) => cube_marker(&plan.expression, fetch),
                Value::Error(cause) => Err(cause.into()),
                _ => Ok(false),
            }
        }
        _ => Ok(false),
    }
}
