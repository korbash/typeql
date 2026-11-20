//! Decode immutable call inputs; all aggregate typing and grouping is in the kernel.
use super::*;
use crate::formula::ExpressionKind;
use crate::semantic_plan::aggregate as kernel;
use crate::temporal::Builtins;
impl Evaluator {
    pub(super) fn cube(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, fetch)?;
        if let Operation::CubePopulation(by) = &formula.operation {
            let keys = self.group_keys(&inputs, Some(by), fetch)?;
            let first = keys.first().ok_or("cube requires named axes")?;
            let Expr::Input(first_id) = &first.expression else {
                return Err("cube requires named scalar axes".into());
            };
            let source_key = first.source_key.clone();
            let input = Source::Input(first_id.clone());
            let (dtype, group) = kernel::group(input, &source_key, keys, &self.builtins)?;
            if !matches!(dtype, Type::Cube(_)) {
                return Err("cube requires named axes".into());
            }
            return Completed::new(
                Value::Set {
                    plan: super::super::values::SetPlan::Static(dtype.clone()),
                    source: Some(group_source(group)?),
                },
                StaticType::Set(dtype),
            );
        }
        let [input] = inputs.as_slice() else {
            return Err("cube builder expects one receiver".into());
        };
        if matches!(
            formula.operation,
            Operation::CubeAxis(_) | Operation::CubeLevel
        ) {
            let StaticType::Set(domain @ Type::Cube(schema)) = &input.value.r#type else {
                return Err("axis requires a cube row dimension".into());
            };
            let source = Source::Nominal {
                domain: domain.clone(),
            };
            let identity = Expr::Node(Box::new(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Field {
                    plan: source.clone(),
                    name: crate::model::FACT_IDENTITY.into(),
                },
            }));
            let (expression, result, nullable) =
                if let Operation::CubeAxis(role) = &formula.operation {
                    let index = schema
                        .roles
                        .keys()
                        .position(|name| name == role)
                        .ok_or("unknown cube role")?;
                    let axis = &schema.roles[role];
                    let cast = crate::model::CubeCast::from_storage(&axis.dtype.storage_kind()?);
                    let projection = crate::model::CubeProjection::Value {
                        cast,
                        rolled: axis.rolled,
                        keyed: false,
                    };
                    let expression = ExpressionKind::CubeAxis {
                        row: identity,
                        index,
                        projection,
                    };
                    let result = if axis.rolled {
                        axis.dtype.union(self.builtins.require("Null")?)?
                    } else {
                        axis.dtype.clone()
                    };
                    (expression, result, axis.rolled)
                } else {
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
                    (
                        ExpressionKind::CubeLevel {
                            row: identity,
                            roles,
                        },
                        result,
                        false,
                    )
                };
            let expression = Expr::Node(Box::new(Expression {
                meta: Default::default(),
                kind: expression,
            }));
            return Completed::new(
                Value::Metric(MetricPlan {
                    shape: crate::model::MetricShape::Scalar,
                    source,
                    expression: expression,
                    properties: crate::metric_properties::Properties {
                        nullable,
                        unused: false,
                        unused_origins: None,
                    },
                    unique: false,
                }),
                StaticType::Metric(MetricType {
                    domain: domain.clone(),
                    result,
                }),
            );
        }
        let (plan, dtype) = metric(input)?;
        let Type::Cube(schema) = &dtype.domain else {
            return Err("cube result requires a metric on cube rows".into());
        };
        let Operation::CubeLevelOnKeys(present) = &formula.operation else {
            unreachable!()
        };
        if present.iter().any(|role| !schema.roles.contains_key(role)) {
            return Err("cube level contains an unknown role".into());
        }
        let mut axes = Vec::new();
        for (role, axis) in &schema.roles {
            if present.contains(role) {
                axes.push(axis.dtype.clone());
            } else if !axis.rolled {
                return Err("cube level must include all fixed roles".into());
            }
        }
        let domain = kernel::domain(axes, &self.builtins)?;
        let source = Source::CubeLevel {
            metric: input.cell.clone(),
            present: present.clone(),
        };
        let expression = Expr::Node(Box::new(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Field {
                plan: source.clone(),
                name: kernel::LEVEL_VALUE.into(),
            },
        }));
        Completed::new(
            Value::Metric(MetricPlan {
                source,
                expression: expression,
                ..plan.clone()
            }),
            StaticType::Metric(MetricType {
                domain,
                result: dtype.result.clone(),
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
        index: usize,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, fetch)?;
        let input = inputs.first().ok_or("keys needs a grouped dimension")?;
        let (
            Value::Set {
                source: Some(source),
                ..
            },
            StaticType::Set(domain),
        ) = (&input.value.value, &input.value.r#type)
        else {
            return Err("keys requires a grouped dimension".into());
        };
        let resolved = super::super::values::resolve_source(source, &input.formula, &mut *fetch)?;
        let mut group = &resolved;
        while let Source::Filter { input, .. } = group {
            group = input;
        }
        let Source::Group { dimensions, .. } = group else {
            return Err("keys requires an ordinary grouped dimension".into());
        };
        let count = dimensions.len();
        if !(1..=count).contains(&index) {
            return Err(format!("group key position {index} is outside 1..={count}").into());
        }
        let source = Source::Input(input.cell.clone());
        let mut expression = Expr::Node(Box::new(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Field {
                plan: source.clone(),
                name: crate::model::FACT_IDENTITY.into(),
            },
        }));
        let path = std::iter::repeat_n("left".into(), count - index)
            .chain((index > 1).then(|| "right".into()))
            .collect::<Vec<_>>();
        let mut returns = domain.clone();
        if !path.is_empty() {
            (expression, returns) = super::super::product::project(
                expression,
                domain,
                &path,
                self.builtins.require("Null")?,
            )?;
        }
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
                unique: count == 1,
            }),
            StaticType::Metric(MetricType {
                domain: domain.clone(),
                result: returns,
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
        let source = group_source(output.group)?;
        let scalar = crate::semantics::scalar(
            &output.returns,
            self.builtins.require("Null")?,
            output.nullable,
        )?;
        let parents = inputs
            .iter()
            .filter_map(|input| metric(input).ok().map(|(plan, _)| plan.parent_properties()))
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
        let mut indexes = Vec::new();
        kernel::arguments(by, &mut indexes)?;
        let mut keys = Vec::new();
        for (role, index) in indexes {
            let input = inputs.get(index).ok_or("aggregation lost a key input")?;
            let mut key = self.aggregate_input(input, fetch)?;
            if matches!(input.value.r#type, StaticType::Set(_)) {
                self.require_public_fact(&input.cell, &input.value, fetch)?;
                key.shape = crate::model::MetricShape::Scalar;
            }
            if let crate::model::MetricShape::Pair {
                components,
                contains_rollup,
            } = key.shape
            {
                if role.is_some() {
                    return Err("a cube role requires one scalar key metric".into());
                }
                if contains_rollup {
                    return Err("cube axes require distinct names".into());
                }
                let (_, dtype) = metric(input)?;
                let result = &dtype.result;
                let types = super::super::product::component_types(result, components)?;
                for (index, dtype) in types.into_iter().enumerate() {
                    let nullable = !dtype.disjoint(self.builtins.require("Null")?)?;
                    keys.push(kernel::Key {
                        expression: Expr::PairElement {
                            input: input.cell.clone(),
                            index,
                        },
                        dtype,
                        shape: crate::model::MetricShape::Scalar,
                        nullable,
                        source_key: key.source_key.clone(),
                        role: None,
                        rolled: false,
                    });
                }
            } else {
                keys.push(kernel::Key {
                    expression: Expr::Input(input.cell.clone()),
                    dtype: key.value_type,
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

fn group_source(group: kernel::Group) -> Result<Source> {
    let source = match group.filter {
        Some(predicate) => Source::Filter {
            input: Box::new(group.input),
            predicate: predicate,
        },
        None => group.input,
    };
    let input = Box::new(source);
    let dimensions = group.dimensions;
    Ok(match group.cube {
        Some(schema) => Source::Cube {
            input,
            axes: dimensions,
            schema,
        },
        None => Source::Group { input, dimensions },
    })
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
