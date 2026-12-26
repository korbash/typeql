//! Scalar operation typing and expression construction.
use super::{BinaryValue, Expr, Operand, Type};
use crate::datum::Datum;
use crate::formula::ExpressionKind;
use crate::formula::{Expression, Metadata, Operator};
use crate::operations::{BasicMethod, Evaluation, Method as Verb, ScalarCall, ScalarOp};
use crate::storage_kind::StorageKind as Kind;
type Result<T> = std::result::Result<T, crate::CoreError>;

#[derive(Clone)]
pub(crate) enum Operation {
    Date(super::dates::Operation),
    Coalesce,
    Choose,
    Compare(Operator),
    Unary(Operator),
    Boolean(Operator),
    Call(ScalarCall),
}
pub(crate) struct Method {
    pub operation: Operation,
    pub default_zero: bool,
}

pub(crate) fn method(
    method: Verb,
    kind: Kind,
    argument_count: usize,
    year: bool,
) -> Option<Method> {
    let Evaluation::Basic(method) = method.evaluator() else {
        return None;
    };
    let operation = match method {
        BasicMethod::Operation(Operation::Call(ScalarCall::CastBoolean))
            if kind == Kind::String =>
        {
            Operation::Call(ScalarCall::ParseBoolean)
        }
        BasicMethod::Operation(operation) => operation,
        BasicMethod::Contains if kind == Kind::String => Operation::Call(ScalarCall::Contains),
        BasicMethod::ToString if argument_count == 0 => Operation::Call(if kind == Kind::Number {
            ScalarCall::NumberText
        } else {
            ScalarCall::CastString
        }),
        BasicMethod::ToString => Operation::Call(ScalarCall::ToVarchar),
        BasicMethod::ToNumber => Operation::Call(match kind {
            Kind::String => ScalarCall::ToNumber,
            // Only a semantic Year uses calendar extraction. Other temporal
            // types go through the checked conversion table and are rejected.
            _ if year => ScalarCall::YearNumber,
            _ => ScalarCall::CastNumber,
        }),
        BasicMethod::Contains | BasicMethod::Special => return None,
    };
    let default_zero = matches!(operation, Operation::Call(ScalarCall::Round));
    Some(Method {
        operation,
        default_zero,
    })
}
pub(crate) struct Input {
    pub value: Operand,
    pub literal_value: Datum,
}
/// Literal anchoring belongs to the same typed operation as its validation.
pub(crate) fn argument_type(
    operation: &Operation,
    receiver: &Type,
    _position: usize,
    previous: Option<&Type>,
    types: &crate::temporal::Types,
) -> Result<Option<Type>> {
    Ok(match operation {
        Operation::Date(_) => None,
        Operation::Choose => {
            let dtype = previous;
            match dtype {
                Some(dtype) if dtype.storage_kind()? != Kind::Null => Some(dtype.clone()),
                _ => None,
            }
        }
        Operation::Coalesce if receiver.storage_kind()? == Kind::Null => None,
        Operation::Coalesce | Operation::Compare(_) => Some(receiver.clone()),
        Operation::Boolean(_) => Some(types.require("Bool")?.clone()),
        _ => None,
    })
}
pub(crate) struct Public {
    pub method: Verb,
    pub precision: Option<f64>,
}
fn kind(m: &Input, accepted: &[Kind], name: &str) -> Result<()> {
    crate::metrics::require_scalar(m.value.shape, name)?;
    let actual = m.value.dtype.storage_kind()?;
    crate::metrics::require_kind(actual, accepted, &m.value.dtype, name)
}
pub(crate) fn apply(
    operation: &Operation,
    receiver: Input,
    arguments: Vec<Input>,
    types: &crate::temporal::Types,
    public: Option<Public>,
) -> Result<BinaryValue> {
    use Operation::*;
    let name = match operation {
        Date(_) => "temporal method",
        Coalesce => "coalesce",
        Choose => "choose",
        Compare(_) => "compare",
        Unary(_) => "unary",
        Boolean(_) => "boolean",
        Call(_) => "call",
    };
    crate::metrics::require_scalar(receiver.value.shape, name)?;
    for argument in &arguments {
        if argument.value.source_key != receiver.value.source_key
            && !argument.value.source_key.is_unit()
            && !argument.value.parameter
        {
            return Err(format!(
                "metric source mismatch: {} vs {}",
                argument.value.source_key, receiver.value.source_key
            )
            .into());
        }
    }
    let mut returns = receiver.value.dtype.clone();
    let mut nullable = receiver.value.nullable || arguments.iter().any(|a| a.value.nullable);
    let mut compare_date = (false, false);
    let date_plan = if let Date(op) = operation {
        Some(super::dates::plan(op, &receiver, &arguments, types)?)
    } else {
        None
    };
    match operation {
        Date(_) => {
            returns = date_plan.as_ref().unwrap().returns.clone();
        }
        Choose => {
            if arguments.len() != 2 {
                return Err(format!("{name} expects two arguments").into());
            }
            let (condition, yes, no) = (&receiver, &arguments[0], &arguments[1]);
            kind(condition, &[Kind::Boolean, Kind::Null], name)?;
            for branch in [yes, no] {
                crate::metrics::require_scalar(branch.value.shape, name)?;
            }
            let yes_kind = yes.value.dtype.storage_kind()?;
            let no_kind = no.value.dtype.storage_kind()?;
            crate::metrics::require_compatible(yes_kind, no_kind, name)?;
            returns = yes.value.dtype.clone();
            nullable = condition.value.nullable || yes.value.nullable || no.value.nullable;
        }
        Coalesce => {
            for argument in &arguments {
                crate::metrics::require_scalar(argument.value.shape, name)?;
                let a = receiver.value.dtype.storage_kind()?;
                let b = argument.value.dtype.storage_kind()?;
                crate::metrics::require_compatible(a, b, name)?;
            }
            nullable = receiver.value.nullable && arguments.iter().all(|a| a.value.nullable);
        }
        Compare(operator) => {
            let b = arguments.first().ok_or("missing comparison operand")?;
            if b.value.literal && b.literal_value.is_null() {
                let hint = match operator {
                    Operator::Equal => Some("x:is()"),
                    Operator::NotEqual => Some("x:is_not()"),
                    _ => None,
                };
                if let Some(hint) = hint {
                    return Err(
                        format!("comparison with literal nil is unsupported; use {hint}").into(),
                    );
                }
            }
            crate::metrics::require_scalar(b.value.shape, name)?;
            if matches!(
                operator,
                Operator::Less | Operator::LessEqual | Operator::Greater | Operator::GreaterEqual
            ) {
                for operand in [&receiver, b] {
                    crate::metrics::require_ordered(
                        &operand.value.dtype,
                        operator.as_str(),
                        types,
                    )?;
                }
            }
            let a_kind = receiver.value.dtype.storage_kind()?;
            let b_kind = b.value.dtype.storage_kind()?;
            crate::metrics::require_comparable(
                (a_kind, &receiver.value.dtype),
                (b.value.value_type.storage_kind()?, &b.value.value_type),
                operator.as_str(),
                types,
            )?;
            if matches!(a_kind, Kind::DateTime | Kind::Date)
                && matches!(b_kind, Kind::DateTime | Kind::Date)
            {
                let day = types.require("Day")?;
                let left_date = receiver.value.dtype.subtype(day)?;
                let right_date = b.value.dtype.subtype(day)?;
                compare_date = (left_date && !right_date, right_date && !left_date);
            }
            returns = types.require("Bool")?.clone();
            if let (Operator::Equal | Operator::NotEqual, Some(equal)) =
                (operator, equality(&receiver, b, types)?)
            {
                returns = returns.literal(&(equal == (*operator == Operator::Equal)).into())?;
            }
        }
        Unary(operator) => match operator {
            Operator::Subtract => {
                kind(&receiver, &[Kind::Number], "unary -")?;
                returns = if crate::temporal::is_temporal(&receiver.value.value_type, types)? {
                    receiver.value.value_type.clone()
                } else {
                    // Negation keeps integers integral; a finite literal set
                    // is not closed under negation, so it widens to Integer.
                    let integer = types.require("Integer")?;
                    let value = receiver.value.dtype.without_null(types.require("Null")?)?;
                    if value.subtype(integer)? {
                        integer.clone()
                    } else {
                        types.require("Number")?.clone()
                    }
                };
            }
            Operator::Not => {
                kind(&receiver, &[Kind::Boolean], "not")?;
                returns = types.require("Bool")?.clone();
                if let Some(value) = truth(&receiver, types)? {
                    returns = returns.literal(&(!value).into())?;
                }
            }
            _ => return Err("invalid unary operator".into()),
        },
        Boolean(operator) => {
            kind(&receiver, &[Kind::Boolean, Kind::Null], name)?;
            let b = arguments.first().ok_or("missing boolean operand")?;
            kind(b, &[Kind::Boolean, Kind::Null], name)?;
            (returns, nullable) = boolean_result(*operator, &receiver, b, types)?;
        }
        Call(function) => {
            let (name, result, min, max) = function.signature();
            if !(min..=max).contains(&(arguments.len() + 1)) {
                return Err(format!(
                    "invalid argument count for {name}: got {}, expected {min}..={max}",
                    arguments.len() + 1
                )
                .into());
            }
            if let ScalarOp::Cast(target) = function.operation() {
                crate::scalar::validate_public_cast(
                    &receiver.value.dtype,
                    target,
                    types.require("Null")?,
                )?;
            }
            returns = types.require(result)?.clone();
            if matches!(function, ScalarCall::Lower | ScalarCall::Upper) {
                let input = receiver.value.dtype.without_null(types.require("Null")?)?;
                if let Some(mapped) = finite_case_map(&input, &returns, *function)? {
                    returns = mapped;
                }
            }
            // The text of an integer is a string that parses as an integer
            // (`tq.String(tq.Integer)`): no other text literal equals it.
            if matches!(function, ScalarCall::CastString | ScalarCall::NumberText)
                && receiver
                    .value
                    .dtype
                    .without_null(types.require("Null")?)?
                    .subtype(types.require("Integer")?)?
            {
                returns = crate::sets::TextParser::Integer.refinement();
            }
        }
    }
    let call = match operation {
        Call(function) => Some(*function),
        Date(_) => date_plan
            .as_ref()
            .and_then(|plan| plan.call.as_deref())
            .and_then(ScalarCall::from_name),
        _ => None,
    };
    if let Some(ScalarOp::Parse(parser)) = call.map(ScalarCall::operation) {
        nullable |= !arguments.is_empty()
            || !parser.guaranteed_by(&receiver.value.dtype, types.require("Null")?)?;
    }
    if let Some(public) = public {
        // The absolute value of an integer is an integer.
        if call.is_some_and(|call| crate::semantics::integer_operation(call, public.precision))
            || public.method == Verb::Abs
                && receiver.value.dtype.subtype(types.require("Integer")?)?
        {
            returns = types.require("Integer")?.clone();
        }
    }
    let leaf = |input: &Input| input.value.expression.clone();
    let plan = if let Some(plan) = &date_plan {
        plan.expression(&receiver, &arguments)
    } else {
        let a = leaf(&receiver);
        let node = match operation {
            Date(_) => unreachable!("temporal plan already built"),
            Choose => {
                let (condition, yes, no) = (a, leaf(&arguments[0]), leaf(&arguments[1]));
                let mut branches = Vec::new();
                if receiver.value.nullable {
                    branches.push(crate::formula::Branch {
                        when: Expr::Node(Box::new(Expression {
                            meta: Metadata::default(),
                            kind: ExpressionKind::NullCheck {
                                value: condition.clone(),
                            },
                        })),
                        then_value: Expr::Node(Box::new(Expression {
                            meta: Metadata::default(),
                            kind: ExpressionKind::Null {},
                        })),
                    });
                }
                branches.push(crate::formula::Branch {
                    when: condition,
                    then_value: yes,
                });
                Expression {
                    meta: Metadata::default(),
                    kind: ExpressionKind::Case {
                        branches,
                        default: no,
                    },
                }
            }
            Coalesce => Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Coalesce {
                    arguments: std::iter::once(a)
                        .chain(arguments.iter().map(leaf))
                        .collect(),
                },
            },
            Compare(operator) => Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Compare {
                    operator: *operator,
                    left: a.instant(compare_date.0),
                    right: leaf(&arguments[0]).instant(compare_date.1),
                },
            },
            Unary(operator) => Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Unary {
                    operator: *operator,
                    operand: a,
                },
            },
            Boolean(operator) => Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Boolean {
                    operator: *operator,
                    left: a,
                    right: leaf(&arguments[0]),
                },
            },
            Call(function) => Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Call {
                    name: function.signature().0.into(),
                    arguments: std::iter::once(a)
                        .chain(arguments.iter().map(leaf))
                        .collect(),
                },
            },
        };
        Expr::Node(Box::new(node))
    };
    Ok(BinaryValue {
        expression: plan,
        source: receiver.value.source,
        returns,
        nullable,
    })
}

/// Case conversion agrees across the supported dialects on ASCII.
/// A single unknown mapping makes the whole image unknown.
fn finite_case_map(input: &Type, string: &Type, call: ScalarCall) -> Result<Option<Type>> {
    let Some(values) = input.finite_literals() else {
        return Ok(None);
    };
    let mut mapped = std::collections::BTreeSet::new();
    for (_, value) in values {
        crate::interrupt::check()?;
        let Datum::String(text) = value else { return Ok(None) };
        if !text.is_ascii() {
            return Ok(None);
        }
        mapped.insert(match call {
            ScalarCall::Lower => text.to_ascii_lowercase(),
            ScalarCall::Upper => text.to_ascii_uppercase(),
            _ => unreachable!(),
        });
    }
    let parts = mapped
        .into_iter()
        .map(|text| string.literal(&Datum::String(text)))
        .collect::<Result<Vec<_>>>()?;
    Ok(Some(Type::join_parts(parts)?))
}

/// The exact type of an operand: a literal keeps its singleton type.
fn exact(input: &Input) -> &Type {
    if input.value.literal {
        &input.value.value_type
    } else {
        &input.value.dtype
    }
}

/// `a = b` decided by the operand types: disjoint non-null values are never
/// equal, and two equal singletons always are.
fn equality(left: &Input, right: &Input, types: &crate::temporal::Types) -> Result<Option<bool>> {
    let null = types.require("Null")?;
    let (a, b) = (
        exact(left).without_null(null)?,
        exact(right).without_null(null)?,
    );
    if a.is_empty()? || b.is_empty()? {
        return Ok(None);
    }
    if a.disjoint(&b)? {
        return Ok(Some(false));
    }
    let singleton = a.single_literal().is_some();
    Ok((singleton && a == b).then_some(true))
}

/// The truth value of a Boolean operand whose non-null type is one literal.
fn truth(input: &Input, types: &crate::temporal::Types) -> Result<Option<bool>> {
    let null = types.require("Null")?;
    let value = exact(input).without_null(null)?;
    Ok(value
        .single_literal()
        .and_then(|(_, value)| value.as_bool()))
}

/// AND and OR use three-valued logic. An operand narrowed to Null in a
/// reachable CASE still allows the other operand to decide the result.
fn boolean_result(
    operator: Operator,
    a: &Input,
    b: &Input,
    types: &crate::temporal::Types,
) -> Result<(Type, bool)> {
    let absorbing = match operator {
        Operator::And => false,
        Operator::Or => true,
        _ => return Err("invalid boolean operator".into()),
    };
    let boolean = types.require("Bool")?;
    let null = types.require("Null")?;
    for (input, peer) in [(a, b), (b, a)] {
        if exact(input) == null {
            // Only FALSE AND NULL and TRUE OR NULL have a non-null result.
            let decisive = boolean.literal(&absorbing.into())?;
            if exact(peer).disjoint(&decisive)? {
                return Ok((null.clone(), true));
            }
            let nullable = peer.value.nullable || !exact(peer).subtype(&decisive)?;
            return Ok((decisive, nullable));
        }
    }
    let (left, right) = (truth(a, types)?, truth(b, types)?);
    let result = if left == Some(absorbing) || right == Some(absorbing) {
        boolean.literal(&absorbing.into())?
    } else if left == Some(!absorbing) && right == Some(!absorbing) {
        boolean.literal(&(!absorbing).into())?
    } else {
        boolean.clone()
    };
    Ok((result, a.value.nullable || b.value.nullable))
}

#[cfg(test)]
mod tests {
    use super::*;
    type In = Input;
    type Out = BinaryValue;
    fn input(name: &str, dtype: &str, source: &str) -> In {
        use crate::semantic_plan::identity::BuiltinKind::*;
        let dtype = Type::builtin(match dtype {
            "null" => Null,
            "boolean" => Bool,
            "number" => Number,
            _ => unreachable!(),
        });
        Input {
            value: Operand {
                expression: Expr::Input(crate::storage::CellId::fixture(name)),
                dtype: dtype.clone(),
                value_type: dtype.clone(),
                shape: crate::model::MetricShape::Scalar,
                nullable: false,
                source: super::super::values::Source::Unit,
                source_key: super::super::values::ResolvedSourceKey::fixture(source),
                parameter: false,
                literal: false,
                literal_integral: None,
            },
            literal_value: Datum::Null,
        }
    }
    #[test]
    fn boolean_operands_accept_exact_null_on_either_side_and_keep_the_decisive_value() -> Result<()>
    {
        use crate::semantic_plan::identity::BuiltinKind::*;
        let types: crate::temporal::Types = [Bool, Null]
            .into_iter()
            .map(|kind| (kind.name().into(), Type::builtin(kind)))
            .collect();
        let truth_type = |value: Option<bool>| match value {
            Some(value) => types["Bool"].literal(&value.into()),
            None => Ok(types["Null"].clone()),
        };
        let operand = |value: Option<bool>| -> Result<In> {
            let mut item = input("operand", "boolean", "Row");
            item.value.nullable = value.is_none();
            item.value.dtype = truth_type(value)?;
            item.value.value_type = item.value.dtype.clone();
            Ok(item)
        };
        let (f, t, n) = (Some(false), Some(true), None);
        for (operator, rows, decisive) in [
            (Operator::And, [[f, f, f], [f, t, n], [f, n, n]], f),
            (Operator::Or, [[f, t, n], [t, t, t], [n, t, n]], t),
        ] {
            let operation = Operation::Boolean(operator);
            let run = |left, right| apply(&operation, left, vec![right], &types, None);
            for (a, row) in [f, t, n].into_iter().zip(rows) {
                for (b, expected) in [f, t, n].into_iter().zip(row) {
                    let result = run(operand(a)?, operand(b)?)?;
                    assert_eq!(
                        result.returns,
                        truth_type(expected)?,
                        "{a:?} {operator:?} {b:?}"
                    );
                    assert_eq!(result.nullable, expected.is_none());
                }
            }
            // A nullable singleton may still be absent, even when its
            // non-null value would decide the entire operation.
            let mut optional = operand(decisive)?;
            optional.value.nullable = true;
            optional.value.value_type = optional.value.dtype.union(&types["Null"])?;
            let result = run(optional, operand(n)?)?;
            assert_eq!(result.returns, truth_type(decisive)?);
            assert!(result.nullable);
            assert!(run(operand(n)?, input("number", "number", "Row")).is_err());
            assert!(run(input("number", "number", "Row"), operand(n)?).is_err());
        }
        Ok(())
    }

    #[test]
    fn comparisons_distinguish_literal_nil_and_validate_sources() {
        use crate::semantic_plan::identity::BuiltinKind::*;
        let types = [Number, Bool, Null]
            .into_iter()
            .map(|kind| (kind.name().into(), Type::builtin(kind)))
            .collect();
        for (operator, hint) in [
            (Operator::Equal, "x:is()"),
            (Operator::NotEqual, "x:is_not()"),
        ] {
            let mut null = input("nil", "null", "unit");
            null.value.literal = true;
            null.value.nullable = true;
            let result: Result<Out> = apply(
                &Operation::Compare(operator),
                input("a", "number", "Item"),
                vec![null],
                &types,
                None,
            );
            assert!(
                matches!(result, Err(crate::CoreError::Invalid(cause)) if cause.contains(hint))
            );
            let mut nullable = input("nullable", "number", "Item");
            nullable.value.nullable = true;
            let compared: Out = apply(
                &Operation::Compare(operator),
                input("a", "number", "Item"),
                vec![nullable],
                &types,
                None,
            )
            .unwrap();
            assert!(
                compared.nullable,
                "nullable expressions remain comparison operands"
            );
        }
        let mismatch: Result<Out> = apply(
            &Operation::Compare(Operator::Equal),
            input("a", "number", "Item"),
            vec![input("b", "number", "Other")],
            &types,
            None,
        );
        assert!(
            matches!(mismatch,Err(crate::CoreError::Invalid(cause)) if cause=="metric source mismatch: logical source vs logical source")
        );
    }
}
