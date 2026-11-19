//! Total logical membership over typed operands and logical populations.
//! Both construction and saved substitution lower the same analyzed check.
use super::{Expr, Operand, SourceKey, Type};
use crate::{
    formula::{Expression, Metadata, Operator},
    membership::Check,
    temporal::Builtins,
};
type Result<T> = std::result::Result<T, crate::CoreError>;
/// A dynamic set carries its actual candidate identity and logical source. Its
/// conservative type alone never identifies its population.
pub(crate) struct Population<I, P, S> {
    pub target: Type,
    pub kind: String,
    pub candidate: Expr<I, P, S>,
    pub source: S,
    pub dynamic: bool,
    pub parameter: bool,
}
fn node<I, P, S>(value: Expression<Expr<I, P, S>, P, S>) -> Expr<I, P, S> {
    Expr::Node(Box::new(value))
}
fn literal<I, P, S>(value: serde_json::Value) -> Expr<I, P, S> {
    node(Expression::Literal {
        meta: Metadata::default(),
        value,
    })
}
fn total<I, P, S>(value: Expr<I, P, S>) -> Expr<I, P, S> {
    node(Expression::Coalesce {
        meta: Metadata::default(),
        arguments: vec![value, literal(false.into())],
    })
}
fn equal<I, P, S>(left: Expr<I, P, S>, right: Expr<I, P, S>) -> Expr<I, P, S> {
    total(node(Expression::Compare {
        meta: Metadata::default(),
        operator: Operator::Equal,
        left,
        right,
    }))
}
pub(crate) fn build<I: Clone, P: Clone, S: Clone>(
    check: &Check,
    raw: &Expr<I, P, S>,
    populations: &[Population<I, P, S>],
) -> Result<Expr<I, P, S>> {
    Ok(match check {
        Check::Constant(value) => literal((*value).into()),
        Check::Null { negated } => node(Expression::NullCheck {
            meta: Metadata {
                negated: Some(*negated),
                ..Default::default()
            },
            value: raw.clone(),
        }),
        Check::Equal(value) => equal(raw.clone(), literal(value.clone())),
        Check::EqualInstant { value, input_date } => equal(
            raw.clone().instant(*input_date),
            Expr::call("to_timestamp", vec![literal(value.clone())]),
        ),
        Check::Not(part) => node(Expression::Unary {
            meta: Metadata::default(),
            operator: Operator::Not,
            operand: build(part, raw, populations)?,
        }),
        Check::Union(parts) | Check::Intersection(parts) => {
            let mut parts = parts.iter();
            let mut value = build(
                parts.next().ok_or("empty membership check")?,
                raw,
                populations,
            )?;
            for part in parts {
                value = node(Expression::Boolean {
                    meta: Metadata::default(),
                    operator: if matches!(check, Check::Union(_)) {
                        Operator::Or
                    } else {
                        Operator::And
                    },
                    left: value,
                    right: build(part, raw, populations)?,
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
            let meta = Metadata { value_kind: Some(population.kind.clone()), ..Default::default() };
            let value = raw.clone();
            let candidate = population.candidate.clone();
            total(node(if population.parameter {
                Expression::In { meta, value, candidates: vec![candidate] }
            } else {
                Expression::InQuery { meta, value, candidate, candidate_source: population.source.clone() }
            }))
        }
    })
}
pub(crate) fn apply<I: Clone, P: Clone, S: Clone, K: SourceKey>(
    value: Operand<I, S, K>,
    target: &Type,
    population: Option<Population<I, P, S>>,
    types: &crate::temporal::Types,
) -> Result<super::BinaryValue<I, S, P, S>> {
    apply_many(value, vec![(target.clone(), population)], false, types)
}
/// Each target is analyzed independently, so two Defined metrics sharing a
/// domain retain their own populations. Combining checks needs no set union.
pub(crate) fn apply_many<I: Clone, P: Clone, S: Clone, K: SourceKey>(
    value: Operand<I, S, K>,
    targets: Vec<(Type, Option<Population<I, P, S>>)>,
    negated: bool,
    types: &crate::temporal::Types,
) -> Result<super::BinaryValue<I, S, P, S>> {
    crate::metrics::require_scalar(value.shape, "is")?;
    let mut expressions = Vec::new();
    let mut formulas = Vec::new();
    for (target, population) in targets {
        let check = crate::membership::symbolic(
            &value.temporal_type, &target, types,
            population.as_ref().is_some_and(|p| p.dynamic),
        )?;
        let populations = population.into_iter().collect::<Vec<_>>();
        expressions.push(build(&check, &Expr::Input(value.expression.clone()), &populations)?);
        formulas.push(build(&check, &Expr::Input(value.formula.clone()), &populations)?);
    }
    // Balanced boolean trees also support tables larger than Lua's vararg limit
    // without producing an expression nested once per candidate.
    fn union<I, P, S>(mut parts: Vec<Expr<I, P, S>>) -> Expr<I, P, S> {
        if parts.is_empty() { return literal(false.into()); }
        while parts.len() > 1 {
            let mut next = Vec::new();
            let mut iter = parts.into_iter();
            while let Some(left) = iter.next() {
                next.push(match iter.next() {
                    Some(right) => node(Expression::Boolean {
                        meta: Metadata::default(), operator: Operator::Or, left, right,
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
        if !negated { return value; }
        match value {
            Expr::Node(node_value) => match *node_value {
                Expression::NullCheck { mut meta, value } => {
                    meta.negated = Some(!meta.negated.unwrap_or(false));
                    node(Expression::NullCheck { meta, value })
                }
                other => node(Expression::Unary { meta: Metadata::default(), operator: Operator::Not, operand: node(other) }),
            },
            other => node(Expression::Unary { meta: Metadata::default(), operator: Operator::Not, operand: other }),
        }
    };
    Ok(super::BinaryValue {
        expression: finish(expressions), formula: finish(formulas),
        source: value.source, returns: types.require("Bool")?.clone(), nullable: false,
    })
}
/// Range parameters are declarations, not arbitrary calls or nullable functions.
pub(crate) fn parameter<I, P, S>(
    name: &str,
    description: &str,
    value_type: &str,
) -> Result<Expr<I, P, S>> {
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
    Ok(node(Expression::Parameter {
        meta: Metadata {
            description: Some(description.into()),
            value_type: Some(value_type.into()),
            ..Default::default()
        },
        name: name.into(),
    }))
}
