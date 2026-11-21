//! Decode immutable call inputs; all aggregate typing and grouping is in the kernel.
use super::*;
use crate::formula::ExpressionKind;
use crate::semantic_plan::aggregate as kernel;
use crate::temporal::Builtins;
impl Evaluator {
    pub(super) fn group_population(
        &mut self,
        formula: &CellFormula,
        by: &cell_operation::Argument,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, fetch)?;
        let keys = self.group_keys(&inputs, Some(by), fetch)?;
        let first = keys.first().ok_or("group population requires named keys")?;
        let Expr::Input(first_id) = &first.expression else {
            return Err("group population requires scalar keys".into());
        };
        let input = Source::Input(*first_id);
        let source_key = first.source_key.clone();
        let (domain, group) = kernel::group(input, &source_key, keys, &self.builtins)?;
        Completed::new(
            Value::Set {
                plan: super::super::values::SetPlan::Static(domain.clone()),
                source: Some(group_source(group)),
            },
            StaticType::Set(domain),
        )
    }

    pub(super) fn cube_level(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, fetch)?;
        let [input] = inputs.as_slice() else {
            return Err("cube level expects one row dimension".into());
        };
        let StaticType::Set(domain @ Type::Cube(schema)) = &input.value.r#type else {
            return Err("level requires a cube row dimension".into());
        };
        let roles = schema
            .roles
            .iter()
            .map(|(name, axis)| crate::model::CubeRole {
                name: name.clone(),
                rolled: axis.rolled,
            })
            .collect::<Vec<_>>();
        let result = Type::CubeLevel(Some(
            roles
                .iter()
                .map(|role| (role.name.clone(), role.rolled))
                .collect(),
        ));
        let source = Source::Nominal {
            domain: domain.clone(),
        };
        let expression = Expr::Node(Box::new(Expression {
            meta: Default::default(),
            kind: ExpressionKind::CubeLevel {
                row: row_identity(source.clone()),
                roles,
            },
        }));
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source,
                expression,
                properties: crate::metric_properties::Properties {
                    nullable: false,
                    unused: false,
                    unused_origins: None,
                },
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain: domain.clone(),
                result,
            }),
        )
    }

    pub(super) fn cube_key(
        &mut self,
        formula: &CellFormula,
        arguments: &[cell_operation::Argument],
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        if !arguments.is_empty() {
            return Err("cube expects no arguments".into());
        }
        let inputs = self.check_inputs(formula, fetch)?;
        let input = inputs.first().ok_or("cube expects a key metric")?;
        let (plan, dtype) = metric(input)?;
        crate::metrics::require_scalar(plan.shape, "cube")?;
        let expression = Expr::Node(Box::new(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Cube {
                value: Expr::Input(input.cell.clone()),
            },
        }));
        Completed::new(
            Value::Metric(MetricPlan {
                source: Source::Input(input.cell.clone()),
                expression: expression,

                ..plan.clone()
            }),
            StaticType::Metric(dtype.clone()),
        )
    }

    pub(super) fn group_key(
        &mut self,
        formula: &CellFormula,
        role: &str,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, fetch)?;
        let input = inputs
            .first()
            .ok_or("group key requires a grouped dimension")?;
        let (Operation::GroupPopulation(by), StaticType::Set(domain)) =
            (&input.formula.operation, &input.value.r#type)
        else {
            return Err("group key requires a grouped dimension".into());
        };
        let roles = kernel::arguments(Some(by))?;
        let index = roles
            .iter()
            .position(|(name, _)| *name == role)
            .ok_or("unknown group key")?;
        let count = roles.len();
        let (source, expression, result, nullable) = if let Type::Cube(schema) = domain {
            let axis = &schema.roles[role];
            let source = Source::Nominal {
                domain: domain.clone(),
            };
            let projection = crate::model::CubeProjection::Value {
                cast: crate::model::CubeCast::from_storage(axis.dtype.storage_kind()?),
                rolled: axis.rolled,
                keyed: false,
            };
            let expression = Expr::Node(Box::new(Expression {
                meta: Default::default(),
                kind: ExpressionKind::CubeAxis {
                    row: row_identity(source.clone()),
                    index,
                    projection,
                },
            }));
            let result = if axis.rolled {
                axis.dtype.union(self.builtins.require("Null")?)?
            } else {
                axis.dtype.clone()
            };
            (source, expression, result, axis.rolled)
        } else {
            let source = Source::Input(input.cell);
            let path = std::iter::repeat_n("left".into(), count - index - 1)
                .chain((index > 0).then(|| "right".into()))
                .collect::<Vec<_>>();
            let (expression, result) = super::super::product::project(
                row_identity(source.clone()),
                domain,
                &path,
                self.builtins.require("Null")?,
            )?;
            (source, expression, result, false)
        };
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source,
                expression,
                properties: crate::metric_properties::Properties {
                    nullable,
                    unused: false,
                    unused_origins: None,
                },
                unique: !matches!(domain, Type::Cube(_)) && count == 1,
            }),
            StaticType::Metric(MetricType {
                domain: domain.clone(),
                result,
            }),
        )
    }

    pub(super) fn aggregate(
        &mut self,
        formula: &CellFormula,
        method: Method,
        arguments: &[cell_operation::Argument],
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, fetch)?;
        let first = inputs
            .first()
            .ok_or("aggregate requires a metric or dimension")?;
        let receiver = self.aggregate_input(first, fetch)?;

        if arguments.len() > 1 {
            return Err("aggregation expects one options table".into());
        }
        let options = arguments.first();
        if options.is_some_and(|v| v.table().is_none() && !v.is_null()) {
            return Err("aggregation expects an options table".into());
        }
        let keys = self.group_keys(&inputs, options.and_then(|value| value.option("by")), fetch)?;
        let output = kernel::apply(method, receiver, keys, &self.builtins)?;
        let source = group_source(output.group);
        let scalar = crate::semantics::scalar(
            &output.returns,
            self.builtins.require("Null")?,
            output.nullable,
        )?;
        let properties =
            inferred_properties(crate::model::MetricShape::Scalar, scalar.nullable, &inputs);
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source,
                expression: output.expression,

                properties,
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain: output.domain,
                result: scalar.returns,
            }),
        )
    }
    fn group_keys(
        &mut self,
        inputs: &[Input],
        by: Option<&cell_operation::Argument>,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Vec<kernel::Key>> {
        kernel::arguments(by)?
            .into_iter()
            .map(|(role, index)| {
                let input = inputs.get(index).ok_or("aggregation lost a key input")?;
                let mut key = self.aggregate_input(input, fetch)?;
                if matches!(input.value.r#type, StaticType::Set(_)) {
                    self.require_public_fact(&input.cell, &input.value, fetch)?;
                    key.shape = crate::model::MetricShape::Scalar;
                }
                Ok(kernel::Key {
                    expression: Expr::Input(input.cell),
                    dtype: key.value_type,
                    shape: key.shape,
                    nullable: key.nullable,
                    source_key: key.source_key,
                    role: role.to_owned(),
                    rolled: match &input.value.value {
                        Value::Metric(plan) => cube_marker(&plan.expression, fetch)?,
                        _ => false,
                    },
                })
            })
            .collect()
    }
    pub(super) fn aggregate_input(
        &mut self,
        input: &Input,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Operand> {
        Ok(match (&input.value.value, &input.value.r#type) {
            (Value::Metric(_), StaticType::Metric(_)) => self.basic_input(input, fetch)?.value,
            (
                Value::Set {
                    source: Some(source),
                    ..
                },
                StaticType::Set(dtype),
            ) => {
                let dtype = dtype.clone();
                let resolved =
                    super::super::values::resolve_source(source, &input.formula, &mut *fetch)?;
                Operand {
                    expression: Expr::Input(input.cell.clone()),

                    dtype: dtype.clone(),
                    value_type: dtype,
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

fn row_identity(source: Source) -> ExpressionPlan {
    Expr::Node(Box::new(Expression {
        meta: Default::default(),
        kind: ExpressionKind::Field {
            plan: source,
            name: crate::model::FACT_IDENTITY.into(),
        },
    }))
}

fn group_source(group: kernel::Group) -> Source {
    let source = match group.filter {
        Some(predicate) => Source::Filter {
            input: Box::new(group.input),
            predicate: predicate,
        },
        None => group.input,
    };
    let input = Box::new(source);
    let dimensions = group.dimensions;
    match group.cube {
        Some(schema) => Source::Cube {
            input,
            axes: dimensions,
            schema,
        },
        None => Source::Group { input, dimensions },
    }
}

pub(super) fn cube_marker(
    expression: &ExpressionPlan,
    fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
) -> Result<bool> {
    match expression {
        Expr::Node(node) => Ok(matches!(
            node.as_ref(),
            Expression {
                kind: ExpressionKind::Cube { .. },
                ..
            }
        )),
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
