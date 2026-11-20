//! Total logical membership over typed operands and logical populations.
//! Both construction and saved substitution lower the same analyzed check.
use super::values::Source;
use super::{Expr, Operand, Type};
use crate::formula::ExpressionKind;
use crate::{
    formula::{Expression, Metadata, Operator},
    membership::Check,
    temporal::Builtins,
};
type Result<T> = std::result::Result<T, crate::CoreError>;
/// A dynamic set carries its actual candidate identity and logical source. Its
/// conservative type alone never identifies its population.
pub(crate) struct Population {
    pub target: Type,
    pub kind: crate::storage_kind::StorageKind,
    pub candidate: Expr,
    pub source: Source,
    pub dynamic: bool,
    pub parameter: bool,
}
fn node(value: Expression<Expr, Source, Source>) -> Expr {
    Expr::Node(Box::new(value))
}
fn literal(value: crate::datum::Datum) -> Expr {
    node(Expression {
        meta: Metadata::default(),
        kind: ExpressionKind::Literal { value },
    })
}
fn total(value: Expr) -> Expr {
    node(Expression {
        meta: Metadata::default(),
        kind: ExpressionKind::Coalesce {
            arguments: vec![value, literal(false.into())],
        },
    })
}
fn equal(left: Expr, right: Expr) -> Expr {
    total(node(Expression {
        meta: Metadata::default(),
        kind: ExpressionKind::Compare {
            operator: Operator::Equal,
            left,
            right,
        },
    }))
}
pub(crate) fn build(check: &Check, raw: &Expr, populations: &[Population]) -> Result<Expr> {
    Ok(match check {
        Check::Constant(value) => literal((*value).into()),
        Check::Null { negated } => node(Expression {
            meta: Metadata {
                negated: Some(*negated),
                ..Default::default()
            },
            kind: ExpressionKind::NullCheck { value: raw.clone() },
        }),
        Check::Equal(value) => equal(raw.clone(), literal(value.clone())),
        Check::EqualInstant { value, input_date } => equal(
            raw.clone().instant(*input_date),
            Expr::call("to_timestamp", vec![literal(value.clone())]),
        ),
        Check::Not(part) => node(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Unary {
                operator: Operator::Not,
                operand: build(part, raw, populations)?,
            },
        }),
        Check::Union(parts) | Check::Intersection(parts) => {
            let mut parts = parts.iter();
            let mut value = build(
                parts.next().ok_or("empty membership check")?,
                raw,
                populations,
            )?;
            for part in parts {
                value = node(Expression {
                    meta: Metadata::default(),
                    kind: ExpressionKind::Boolean {
                        operator: if matches!(check, Check::Union(_)) {
                            Operator::Or
                        } else {
                            Operator::And
                        },
                        left: value,
                        right: build(part, raw, populations)?,
                    },
                });
            }
            value
        }
        Check::Integer => equal(raw.clone(), Expr::call("floor", vec![raw.clone()])),
        Check::Modulo(step) => equal(
            Expr::call("mod", vec![raw.clone(), literal((*step).into())]),
            literal(0.into()),
        ),
        Check::UtcAlignment(round) => equal(
            Expr::call("convert_timezone", vec![raw.clone(), literal("UTC".into())]),
            match round {
                Some(call) => Expr::call(call, vec![raw.clone()]),
                None => raw.clone(),
            },
        ),
        Check::Lookup(target) => {
            let population = populations
                .iter()
                .find(|p| &p.target == target)
                .ok_or("membership target has no logical population")?;
            let meta = Metadata {
                value_kind: Some(population.kind.as_str().into()),
                ..Default::default()
            };
            let value = raw.clone();
            let candidate = population.candidate.clone();
            total(node(if population.parameter {
                Expression {
                    meta,
                    kind: ExpressionKind::In {
                        value,
                        candidates: vec![candidate],
                    },
                }
            } else {
                Expression {
                    meta,
                    kind: ExpressionKind::InQuery {
                        value,
                        candidate,
                        candidate_source: population.source.clone(),
                    },
                }
            }))
        }
    })
}
/// Each target is analyzed independently, so two Defined metrics sharing a
/// domain retain their own populations. Combining checks needs no set union.
pub(crate) fn apply_many(
    value: Operand,
    targets: Vec<(Type, Option<Population>)>,
    negated: bool,
    types: &crate::temporal::Types,
) -> Result<super::BinaryValue> {
    crate::metrics::require_scalar(value.shape, "is")?;
    let mut expressions = Vec::new();
    for (target, population) in targets {
        let check = crate::membership::symbolic(
            &value.value_type,
            &target,
            types,
            population.as_ref().is_some_and(|p| p.dynamic),
        )?;
        let populations = population.into_iter().collect::<Vec<_>>();
        expressions.push(build(&check, &value.expression, &populations)?);
    }
    // Balanced boolean trees also support tables larger than Lua's vararg limit
    // without producing an expression nested once per candidate.
    fn union(mut parts: Vec<Expr>) -> Expr {
        if parts.is_empty() {
            return literal(false.into());
        }
        while parts.len() > 1 {
            let mut next = Vec::new();
            let mut iter = parts.into_iter();
            while let Some(left) = iter.next() {
                next.push(match iter.next() {
                    Some(right) => node(Expression {
                        meta: Metadata::default(),
                        kind: ExpressionKind::Boolean {
                            operator: Operator::Or,
                            left,
                            right,
                        },
                    }),
                    None => left,
                });
            }
            parts = next;
        }
        parts.pop().unwrap()
    }
    let finish = |parts| {
        let value = union(parts);
        if !negated {
            return value;
        }
        match value {
            Expr::Node(node_value) => match *node_value {
                Expression {
                    mut meta,
                    kind: ExpressionKind::NullCheck { value },
                } => {
                    meta.negated = Some(!meta.negated.unwrap_or(false));
                    node(Expression {
                        meta,
                        kind: ExpressionKind::NullCheck { value },
                    })
                }
                other => node(Expression {
                    meta: Metadata::default(),
                    kind: ExpressionKind::Unary {
                        operator: Operator::Not,
                        operand: node(other),
                    },
                }),
            },
            other => node(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Unary {
                    operator: Operator::Not,
                    operand: other,
                },
            }),
        }
    };
    Ok(super::BinaryValue {
        expression: finish(expressions),
        source: value.source,
        returns: types.require("Bool")?.clone(),
        nullable: false,
    })
}
/// Range parameters are declarations, not arbitrary calls or nullable functions.
pub(crate) fn parameter(name: &str, description: &str, value_type: &str) -> Result<Expr> {
    if name.is_empty()
        || !name
            .chars()
            .enumerate()
            .all(|(i, c)| c == '_' || c.is_ascii_alphabetic() || i > 0 && c.is_ascii_digit())
    {
        return Err("parameter name must be a SQL identifier".into());
    }
    if description.is_empty() {
        return Err("parameter description must be a non-empty string".into());
    }
    Ok(node(Expression {
        meta: Metadata {
            description: Some(description.into()),
            value_type: Some(value_type.into()),
            ..Default::default()
        },
        kind: ExpressionKind::Parameter { name: name.into() },
    }))
}
