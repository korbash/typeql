//! Saved scalar operands adapt current immutable inputs into the shared kernel.
use super::*;
use crate::formula::ExpressionKind;
use crate::semantic_plan::{basic as kernel, BinaryValue};
use crate::storage_kind::StorageKind as Kind;
use cell_operation::{Argument as Syntax, Datum};

fn choice_operand(input: &kernel::Input) -> Result<Type> {
    let dtype = &input.value.value_type;
    if !input.value.nullable && !input.literal_value.is_null() && dtype.tag() != "literal" {
        dtype.literal(&input.literal_value)
    } else {
        Ok(dtype.clone())
    }
}

impl Evaluator {
    pub(super) fn basic_input(
        &self,
        input: &Input,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<kernel::Input> {
        if let (Value::Literal { expression }, StaticType::Literal(dtype)) =
            (&input.value.value, &input.value.r#type)
        {
            let scalar = crate::semantics::scalar(dtype, self.builtins.require("Null")?, false)?;
            let arg = Expr::Input(input.cell.clone());
            return Ok(kernel::Input {
                value: Operand {
                    expression: arg,

                    dtype: scalar.dtype,
                    value_type: scalar.returns,
                    shape: crate::model::MetricShape::Scalar,
                    nullable: scalar.nullable,
                    source: Source::Unit,
                    source_key: Source::Unit.comparison_key()?,
                    parameter: false,
                    literal: false,
                    literal_integral: None,
                },
                literal_value: match expression {
                    Expr::Node(node) => match node.as_ref() {
                        Expression {
                            kind: ExpressionKind::Literal { value, .. },
                            ..
                        } => value.clone(),
                        _ => Datum::Null,
                    },
                    _ => Datum::Null,
                },
            });
        }
        let (plan, dtype) = metric(input)?;
        let returns = dtype.result.clone();
        let scalar = crate::semantics::scalar(&returns, self.builtins.require("Null")?, false)?;
        let resolved = super::super::source::for_cell(&input.cell, fetch)?;
        Ok(kernel::Input {
            value: Operand {
                expression: Expr::Input(input.cell.clone()),

                dtype: scalar.dtype,
                value_type: returns,
                shape: plan.shape,
                nullable: plan.properties.nullable,
                source: Source::Input(input.cell.clone()),
                source_key: resolved.comparison_key(),
                parameter: matches!(&plan.expression,Expr::Node(n) if matches!(n.as_ref(),Expression { kind: ExpressionKind::Parameter {..}, .. })),
                literal: false,
                literal_integral: None,
            },
            literal_value: match &plan.expression {
                Expr::Node(n) => match n.as_ref() {
                    Expression {
                        kind: ExpressionKind::Literal { value, .. },
                        ..
                    } => value.clone(),
                    _ => Datum::Null,
                },
                _ => Datum::Null,
            },
        })
    }
    pub(super) fn basic_literal(
        &mut self,
        literal: &Syntax,
        expected: Option<&Type>,
    ) -> Result<kernel::Input> {
        let value = literal.literal()?;
        let plan = super::super::literal(value, expected, &self.builtins)?;
        let carrier = self.builtins.require(value.scalar_builtin()?)?;
        let value_type = if value.is_null() {
            carrier.clone()
        } else {
            carrier.literal(value)?
        };
        let arg = plan.plan;
        Ok(kernel::Input {
            value: Operand {
                expression: arg,

                dtype: plan.dtype,
                value_type,
                shape: crate::model::MetricShape::Scalar,
                nullable: plan.nullable,
                source: Source::Unit,
                source_key: Source::Unit.comparison_key()?,
                parameter: false,
                literal: true,
                literal_integral: None,
            },
            literal_value: value.clone(),
        })
    }
    pub(super) fn basic(
        &mut self,
        formula: &CellFormula,
        method: Option<Method>,
        arguments: &[Syntax],
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        let operation_is_literal = method == Some(Method::Literal);
        let mut inputs = Vec::new();
        for input in &formula.inputs {
            let CellInput::Cell(cell) = input else {
                continue;
            };
            let (formula, value) = fetch.read(cell)?;
            value.validate_inputs(&formula)?;
            if let Value::Error(cause) = &value.value {
                if operation_is_literal
                    && matches!(formula.operation, Operation::TypedLiteral { .. })
                    && cause.kind == crate::error::SemanticErrorKind::InvalidLiteral
                {
                    return Err(format!(
                        "literal does not belong to the declared dimension: {cause}"
                    )
                    .into());
                }
                return Completed::new(Value::Error(cause.clone()), StaticType::Error);
            }
            inputs.push(Input {
                cell: cell.clone(),
                formula,
                value,
            });
        }
        let first = inputs.first().ok_or("scalar operation requires a metric")?;
        if operation_is_literal || method == Some(Method::AsType) {
            return self.explicit_value(first, inputs.get(1), operation_is_literal, fetch);
        }
        if method == Some(Method::Filter) {
            if let StaticType::Set(domain) = &first.value.r#type {
                let [argument] = arguments else {
                    return Err("filter requires one predicate".into());
                };
                let (key, domain, source) = if let Some(index) = argument.input() {
                    let predicate = inputs.get(index).ok_or_else(broken("filter lost its predicate"))?;
                    if matches!(predicate.value.r#type, StaticType::Set(_)) {
                        return Err("filter expects a Bool metric; use D:is(S) to test membership in a dimension".into());
                    }
                    let (_, dtype) = metric(predicate)?;
                    let (domain, source) = self.filter_preimage(first, predicate, domain, &mut *fetch)?;
                    (dtype.result.clone(), domain, source)
                } else {
                    let literal = self.basic_literal(argument, None)?.value;
                    let truth = self.builtins.require("Bool")?.literal(&true.into())?;
                    let domain = if literal.value_type.disjoint(&truth)? { Type::empty() } else { domain.clone() };
                    let source = Source::Filter {
                        proof: None,
                        input: Box::new(Source::Input(first.cell)),
                        predicate: literal.expression,
                    };
                    (literal.value_type, domain, source)
                };
                let boolean = self.builtins.require("Bool")?;
                let null = self.builtins.require("Null")?;
                let accepted = boolean.union(null)?;
                if !key.subtype(&accepted)? {
                    return Err("filter predicate must be boolean".into());
                }
                return Completed::new(
                    Value::Set {
                        plan: super::super::values::SetPlan::Static(domain.clone()),
                        source: Some(source),
                    },
                    StaticType::Set(domain),
                );
            }
        }
        let mut receiver = self.basic_input(first, fetch)?;
        let kind = receiver.value.dtype.storage_kind()?;
        if method == Some(Method::ToNumber)
            && matches!(kind, Kind::Date | Kind::DateTime | Kind::Time)
            && !receiver
                .value
                .dtype
                .subtype(self.builtins.require("Year")?)?
        {
            return Err(
                format!("{} has no to_number", receiver.value.dtype.subject_name()?).into(),
            );
        }
        let mut arguments = arguments.to_vec();
        if method == Some(Method::Contains)
            && matches!(kind, Kind::Date | Kind::DateTime | Kind::Time)
            && super::super::values::is_parameter(&first.cell, &mut *fetch)?
        {
            return self.range_contains(first, &arguments, &inputs, fetch);
        }
        let operation = if let Operation::Unary(operator) = formula.operation {
            kernel::Operation::Unary(operator)
        } else if let Some(method) = method {
            if let Some(temporal) = super::super::dates::decode(method, kind, &mut arguments)? {
                kernel::Operation::Date(temporal)
            } else {
                let descriptor = kernel::method(
                    method,
                    kind,
                    arguments.len(),
                    method == Method::ToNumber
                        && matches!(kind, Kind::Date | Kind::DateTime)
                        && receiver
                            .value
                            .dtype
                            .subtype(self.builtins.require("Year")?)?,
                )
                .ok_or_else(|| {
                    crate::CoreError::Internal(format!(
                        "saved call method {} has no evaluator",
                        method.name()
                    ))
                })?;
                if descriptor.default_zero && arguments.is_empty() {
                    arguments.push(Syntax::Scalar(Datum::Integer(0)));
                }
                descriptor.operation
            }
        } else {
            unreachable!("scalar evaluator requires a unary operator or method");
        };
        // Decode options before looking at value operands: a nil options table
        // is an omitted option, not a null argument of the scalar operation.
        let strict = matches!(
            operation,
            kernel::Operation::Date(_)
                | kernel::Operation::Compare(_)
                | kernel::Operation::Unary(_)
                | kernel::Operation::Call(_)
        ) && method != Some(Method::Contains);
        // Literal nil equality has its own public diagnostic. A metric whose
        // result is Null remains an ordinary strict comparison operand.
        let nil_equality = matches!(method, Some(Method::Eq | Method::Ne))
            && arguments.iter().any(Syntax::is_null);
        if strict && !nil_equality {
            let mut literal_null = arguments.iter().any(Syntax::is_null);
            // A typed :literal(nil, T) carries T | Null for presentation,
            // but still denotes exactly Null on either side of a comparison.
            if matches!(operation, kernel::Operation::Compare(_)) {
                for input in &inputs {
                    if matches!(input.formula.operation,
                        Operation::Call { method: Method::Literal, .. } | Operation::LiftLiteral
                        | Operation::Literal(_) | Operation::TypedLiteral { .. })
                        && self.exact_literal(input.cell, fetch)?.as_ref() == Some(self.builtins.require("Null")?)
                    {
                        literal_null = true;
                        break;
                    }
                }
            }
            if let Some(result) = self.strict_null(&inputs, literal_null, fetch)? {
                return Ok(result);
            }
        }
        let mut operands: Vec<kernel::Input> = Vec::new();
        for (position, argument) in arguments.iter().enumerate() {
            operands.push(if let Some(index) = argument.input() {
                self.basic_input(inputs.get(index).ok_or_else(broken("call lost a metric input"))?, fetch)?
            } else {
                let expected = kernel::argument_type(
                    &operation,
                    &receiver.value.dtype,
                    position,
                    operands.first().map(|p| &p.value.dtype),
                    &self.builtins,
                )?;
                self.basic_literal(argument, expected.as_ref())?
            });
        }
        // Literal adaptation depends only on types. Anchor once before checking sources.
        if receiver.value.source_key.is_unit() {
            if let Some(peer) = operands.iter().find(|peer| !peer.value.source_key.is_unit()) {
                receiver.value.source = peer.value.source.clone();
                receiver.value.source_key = peer.value.source_key.clone();
            }
        }
        let choice = if matches!(
            operation,
            kernel::Operation::Coalesce | kernel::Operation::Choose
        ) {
            Some((
                choice_operand(&receiver),
                operands
                    .iter()
                    .map(choice_operand)
                    .collect::<Result<Vec<_>>>(),
            ))
        } else {
            None
        };
        let precision = operands
            .first()
            .and_then(|operand| operand.literal_value.as_f64());
        let mut output: BinaryValue = kernel::apply(
            &operation,
            receiver,
            operands,
            &self.builtins,
            method.map(|method| kernel::Public { method, precision }),
        )
        .map_err(|error| {
            let name = method.map_or("unary", |method| method.name());
            super::source_mismatch(error, name, &inputs, &mut *fetch)
        })?;
        if let Some((head, peers)) = choice {
            let (head, peers) = (head?, peers?);
            let null = self.builtins.require("Null")?.clone();
            output.returns = if matches!(operation, kernel::Operation::Coalesce) {
                super::case::coalesce_type(std::iter::once(&head).chain(&peers), &null)?
            } else {
                self.choose_result(
                    formula,
                    first,
                    &head,
                    &peers,
                    &arguments,
                    &inputs,
                    &mut output.expression,
                    fetch,
                )?
            };
            output.nullable = !output.returns.disjoint(&null)?;
        }
        let result = output.returns;
        let scalar =
            crate::semantics::scalar(&result, self.builtins.require("Null")?, output.nullable)?;
        let domain = match output.source.declared_input()? {
            Some(id) => metric(
                inputs
                    .iter()
                    .find(|input| input.cell == *id)
                    .ok_or_else(broken("call source is not an input"))?,
            )?
            .1
            .domain
            .clone(),
            None => metric(first)?.1.domain.clone(),
        };
        let properties = crate::metric_properties::Properties {
            nullable: scalar.nullable,
        };
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: output.source,
                expression: output.expression,

                properties,
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: scalar.returns,
            }),
        )
    }

    fn explicit_value(
        &self,
        receiver: &Input,
        input: Option<&Input>,
        literal: bool,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        let (plan, dtype) = metric(receiver)?;
        crate::metrics::require_scalar(plan.shape, "explicit scalar value")?;
        let null = self.builtins.require("Null")?;
        let (expression, result) = if literal {
            let input = input.ok_or("literal expects a scalar value")?;
            let StaticType::Literal(returns) = &input.value.r#type else {
                return Err("literal expects a scalar value".into());
            };
            (Expr::Input(input.cell.clone()), returns.clone())
        } else {
            let Some(input) = input else {
                return Err("as_type expects a dimension".into());
            };
            let StaticType::Set(target) = &input.value.r#type else {
                return Err("as_type expects a dimension".into());
            };
            let source = dtype.result.without_null(null)?;
            let target_domain =
                super::super::domains::Domain::dimension_cell(&input.cell, fetch)?
                    .ok_or("as_type expects a dimension")?;
            let values = super::super::domains::Domain::values_cell(&receiver.cell, fetch)?
                .map_or_else(
                    || super::super::domains::Domain::typed(source.clone()),
                    |values| values.nonnull(source.clone()),
                );
            if !target_domain.covers(&values)? {
                let name = target.subject_name()?;
                if target == self.builtins.require("Integer")?
                    && source.subtype(self.builtins.require("Number")?)?
                    && matches!(
                        receiver.formula.operation,
                        Operation::Call {
                            method: Method::ToNumber,
                            ..
                        }
                    )
                {
                    return Err(format!("as_type cannot prove {name}; use :floor(), :ceil() or :round() to obtain an Integer").into());
                }
                return Err(format!(
                    "as_type cannot prove {name}; use a conversion or rounding operation"
                )
                .into());
            }
            let target = target.without_null(null)?;
            let mut expression = Expr::Input(receiver.cell.clone());
            let time = Type::builtin(super::super::identity::BuiltinKind::Time);
            if !source.is_empty()? && target.subtype(&time)? {
                let day = self.builtins.require("Day")?;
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
        Completed::new(
            Value::Metric(MetricPlan {
                shape: plan.shape,
                source: Source::Input(receiver.cell.clone()),
                expression: expression,

                properties,
                unique: !literal && plan.unique,
            }),
            StaticType::Metric(MetricType {
                domain: dtype.domain.clone(),
                result,
            }),
        )
    }
}
