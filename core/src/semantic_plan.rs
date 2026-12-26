//! Operation plans use formal inputs of the containing cell formula.
use crate::formula::ExpressionKind;
use crate::formula::{Expression, Metadata, Operator};
use crate::storage::CellId;
use values::{ResolvedSourceKey, Source};
pub(crate) mod aggregate;
pub(crate) mod application;
pub(crate) mod basic;
pub(crate) mod dates;
pub(crate) mod depth;
pub(crate) mod domains;
pub(crate) mod evaluation;
pub(crate) mod identity;
pub(crate) mod membership;
pub(crate) mod product;
pub(crate) mod source;
pub(crate) mod subject;
pub(crate) mod signature;
mod types;
pub(crate) mod values;
use serde::{Deserialize, Serialize};
pub(crate) use types::{Subset, Type, TypeId};
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum Lookup {
    Asof { next: bool },
    Inverse,
    DiscriminatedInverse { selected: CellId },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
// Storage identifies the flattened expression map by these two wire names.
#[serde(rename = "Expr")]
pub(crate) enum Expr {
    Input(CellId),
    Apply {
        function: CellId,
        receiver: CellId,
    },
    Lookup {
        function: CellId,
        receiver: CellId,
        lookup: Lookup,
    },
    #[serde(rename = "Node")]
    Node(#[serde(deserialize_with = "crate::formula::fields::node")] Box<Expression<Expr, Source, Source>>),
    /// Unresolved physical alternatives, with no preferred input.
    ImplementationChoice(Vec<CellId>),
}
impl Expr {
    fn call(name: &str, arguments: Vec<Self>) -> Self {
        Self::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Call {
                name: name.into(),
                arguments,
            },
        }))
    }
    fn unit() -> Self {
        // An empty tuple has no public tuple constructor and cannot collide
        // with scalar strings or any user-constructed tuple.
        Self::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Unit {},
        }))
    }

    fn instant(self, calendar_date: bool) -> Self {
        if calendar_date {
            Self::call("utc_date", vec![self])
        } else {
            self
        }
    }
}
/// A typed operand with its expression and exact logical source.
pub(crate) struct Operand {
    pub expression: Expr,
    pub dtype: Type,
    pub value_type: Type,
    pub shape: crate::model::MetricShape,
    pub nullable: bool,
    pub source: Source,
    pub source_key: ResolvedSourceKey,
    pub parameter: bool,
    pub literal: bool,
    pub literal_integral: Option<bool>,
}
pub(crate) struct BinaryValue {
    pub expression: Expr,
    pub source: Source,
    pub returns: Type,
    pub nullable: bool,
}
/// Complete binary semantics over typed operands.
pub(crate) fn binary(
    operator: Operator,
    mut left: Operand,
    mut right: Operand,
    types: &crate::temporal::Types,
) -> Result<BinaryValue, crate::CoreError> {
    use crate::temporal::BinaryAction;
    let name = if operator == Operator::Concat {
        ".."
    } else {
        operator.as_str()
    };
    let temporal = crate::temporal::binary(name, &left.value_type, &right.value_type, types)?;
    if temporal.as_ref().is_some_and(|p| p.swap) {
        std::mem::swap(&mut left, &mut right);
    }
    let source = if !left.source_key.is_unit() || right.source_key.is_unit() {
        left.source.clone()
    } else {
        right.source.clone()
    };
    let source_key = if !left.source_key.is_unit() {
        &left.source_key
    } else {
        &right.source_key
    };
    if temporal.is_none() && !left.literal && !right.literal {
        for operand in [&left, &right] {
            if operand.source_key != *source_key
                && !operand.source_key.is_unit()
                && !operand.parameter
            {
                return Err(format!(
                    "metric source mismatch: {} vs {}",
                    operand.source_key, source_key
                )
                .into());
            }
        }
    }
    if temporal.is_none() {
        let accepted = if operator == Operator::Concat {
            crate::storage_kind::StorageKind::String
        } else {
            crate::storage_kind::StorageKind::Number
        };
        for operand in [&left, &right] {
            crate::metrics::require_scalar(operand.shape, name)?;
            let kind = operand.dtype.storage_kind()?;
            crate::metrics::require_kind(kind, &[accepted], &operand.dtype, name)?;
        }
    }
    let mut nullable = left.nullable || right.nullable;
    // `x / 0 = null`: the result includes Null unless the divisor is
    // proven nonzero (§3.4).
    if operator == Operator::Divide && !nonzero(&right.value_type)? {
        nullable = true;
    }
    let returns = if let Some(plan) = &temporal {
        plan.returns.clone()
    } else {
        let fallback = types.require(if operator == Operator::Concat {
            "String"
        } else {
            "Number"
        })?;
        crate::semantics::binary_type(crate::semantics::BinaryType {
            operator: Some(operator),
            left: &left.value_type,
            right: &right.value_type,
            integer: types.require("Integer")?,
            null: types.require("Null")?,
            left_literal_integral: left.literal_integral,
            right_literal_integral: right.literal_integral,
            nullable,
        })?
        .unwrap_or_else(|| fallback.clone())
    };
    let date_input = |dtype: &Type| -> Result<bool, crate::CoreError> {
        Ok(matches!(
            dtype.storage_kind()?,
            crate::storage_kind::StorageKind::Date
        ))
    };
    let expression = match temporal.map(|plan| plan.action) {
        Some(BinaryAction::Elapsed) => Expr::call(
            "elapsed_seconds",
            vec![
                left.expression.instant(date_input(&left.dtype)?),
                right.expression.instant(date_input(&right.dtype)?),
            ],
        ),
        Some(BinaryAction::Add {
            calendar_months,
            negate,
            date_result,
        }) => {
            let right = if negate {
                Expr::Node(Box::new(Expression {
                    meta: Metadata::default(),
                    kind: ExpressionKind::Unary {
                        operator: Operator::Subtract,
                        operand: right.expression,
                    },
                }))
            } else {
                right.expression
            };
            let plan = Expr::call(
                if calendar_months {
                    "add_calendar_months"
                } else {
                    "add_elapsed_seconds"
                },
                vec![left.expression.instant(date_input(&left.dtype)?), right],
            );
            if date_result {
                Expr::call("cast_date", vec![plan])
            } else {
                plan
            }
        }
        _ => Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Binary {
                operator,
                left: left.expression,
                right: right.expression,
            },
        })),
    };
    Ok(BinaryValue {
        expression,
        source,
        returns,
        nullable,
    })
}

/// Whether no value of this type is zero. A union or another set without
/// one scalar carrier is not proven nonzero.
pub(crate) fn nonzero(dtype: &Type) -> Result<bool, crate::CoreError> {
    let value = dtype.without_null(&Type::builtin(identity::BuiltinKind::Null))?;
    let carrier = match value.logical_node() {
        Some(crate::sets::Node::Literal { primitive, .. }) => primitive.carrier(),
        _ => value.carrier(),
    };
    if !matches!(carrier, Type::Base(_)) {
        return Ok(false);
    }
    value.disjoint(&carrier.literal(&crate::datum::Datum::Integer(0))?)
}

#[cfg(test)]
mod binary_tests {
    use super::*;
    use crate::storage::CellId;
    #[test]
    fn binary_semantics_accepts_explicit_operands() {
        use crate::semantic_plan::identity::BuiltinKind::*;
        let number = Type::builtin(Number);
        let integer = Type::refined(number.clone(), crate::sets::Predicate::Integer);
        let mut types: crate::temporal::Types =
            [Number, String, Null, Time, Duration, CalendarDuration]
                .into_iter()
                .map(|kind| (kind.name().into(), Type::builtin(kind)))
                .collect();
        types.insert("Integer".into(), integer.clone());
        let operand = |id: &str| Operand {
            expression: Expr::Input(CellId::fixture(id)),
            dtype: integer.clone(),
            value_type: integer.clone(),
            shape: crate::model::MetricShape::Scalar,
            nullable: false,
            source: Source::Input(CellId::fixture(id)),
            source_key: ResolvedSourceKey::fixture("Item"),
            parameter: false,
            literal: false,
            literal_integral: None,
        };
        let result: BinaryValue =
            binary(Operator::Add, operand("a"), operand("b"), &types).unwrap();
        assert_eq!(result.returns, integer);
        assert!(!result.nullable);
        assert!(matches!(result.source, Source::Input(id) if id == CellId::fixture("a")));
        let Expr::Node(node) = result.expression else {
            panic!("owned binary result")
        };
        let Expression {
            kind:
                ExpressionKind::Binary {
                    operator,
                    left,
                    right,
                },
            ..
        } = *node
        else {
            panic!("binary AST")
        };
        assert_eq!(operator, Operator::Add);
        assert!(matches!(left,Expr::Input(id) if id==CellId::fixture("a")));
        assert!(matches!(right,Expr::Input(id) if id==CellId::fixture("b")));
    }
}

pub(crate) struct LiteralValue {
    pub plan: Expr,
    pub dtype: Type,
    pub nullable: bool,
}
/// Arithmetic temporal operands retain the literal's actual carrier. A plain
/// number cannot become an instant or duration merely by sharing its receiver.
/// Other anchoring (including nominal comparisons) stays with its caller.
pub(crate) fn binary_literal(
    value: &crate::datum::Datum,
    expected: &Type,
    types: &crate::temporal::Types,
) -> Result<LiteralValue, crate::CoreError> {
    let expected = if crate::temporal::is_temporal(expected, types)? {
        None
    } else {
        Some(expected)
    };
    literal(value, expected, types)
}
pub(crate) fn literal(
    value: &crate::datum::Datum,
    expected: Option<&Type>,
    types: &crate::temporal::Types,
) -> Result<LiteralValue, crate::CoreError> {
    let carrier = types.require(value.scalar_builtin()?)?;
    let dtype = expected.unwrap_or(carrier);
    let is_null = value.is_null();
    let actual_kind = carrier.storage_kind()?;
    let expected_kind = dtype.storage_kind()?;
    crate::metrics::require_literal(is_null, (actual_kind, carrier), (expected_kind, dtype))?;
    let plan = if is_null {
        Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Null {},
        }))
    } else {
        let nonfinite = value.is_nonfinite();
        Expr::Node(Box::new(Expression {
            meta: Metadata {
                nonfinite,
                ..Default::default()
            },
            kind: ExpressionKind::Literal {
                value: if nonfinite {
                    crate::datum::Datum::Null
                } else {
                    value.clone()
                },
            },
        }))
    };
    Ok(LiteralValue {
        plan,
        dtype: dtype.clone(),
        nullable: is_null,
    })
}
