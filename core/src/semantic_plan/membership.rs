//! Total logical membership over typed operands and logical populations.
//! Both construction and saved substitution lower the same analyzed check.
use super::source::{Kind, ResolvedSource};
use super::values::Source;
use super::{Expr, Operand, Type};
use crate::formula::ExpressionKind;
use crate::{
    formula::{Expression, Metadata, Operator},
    membership::Check,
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
    /// Proof for root-tag checks. Unlike the upper type this retains the
    /// actual whole bases in a union. Never supplied for a dynamic target.
    pub static_source: Option<ResolvedSource>,
}
impl Population {
    fn contains_whole_root(&self, target: &Type) -> bool {
        match self.static_source.as_ref().map(ResolvedSource::kind) {
            Some(Kind::Nominal(domain)) => domain == target,
            Some(Kind::Union(parts)) => {
                parts.contains(ResolvedSource::nominal(target.clone()).id())
            }
            _ => false,
        }
    }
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
                negated: *negated,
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
        Check::Project { input, role, check } => {
            let null = Type::builtin(super::identity::BuiltinKind::Null);
            let field = super::product::project_role(raw.clone(), input, role, &null)?;
            build(check, &field, populations)?
        }
        Check::Integer => total(Expr::call("is_integer", vec![raw.clone()])),
        Check::Parse(parser) => match parser {
            crate::sets::TextParser::Integer => {
                let parsed = Expr::call("to_number", vec![raw.clone()]);
                total(Expr::call("is_integer", vec![parsed]))
            }
            _ => {
                let call = match parser {
                    crate::sets::TextParser::Date => "try_date_text",
                    crate::sets::TextParser::Number => "to_number",
                    crate::sets::TextParser::Time => "try_timestamp_text",
                    crate::sets::TextParser::TimeOfDay => "try_time_text",
                    crate::sets::TextParser::Bool => "try_boolean_text",
                    crate::sets::TextParser::Integer => unreachable!(),
                };
                node(Expression {
                    meta: Metadata { negated: true, ..Default::default() },
                    kind: ExpressionKind::NullCheck { value: Expr::call(call, vec![raw.clone()]) },
                })
            }
        },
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
        Check::Carrier(crate::membership::Carrier::Unit) => {
            total(Expr::call("is_unit_key", vec![raw.clone()]))
        }
        Check::Carrier(crate::membership::Carrier::Product) => {
            let array = total(Expr::call(
                "is_array",
                vec![Expr::call("to_variant", vec![raw.clone()])],
            ));
            node(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Case {
                    branches: vec![crate::formula::Branch {
                        when: array,
                        then_value: build(
                            &Check::Not(Box::new(Check::Carrier(crate::membership::Carrier::Unit))),
                            raw,
                            populations,
                        )?,
                    }],
                    default: literal(false.into()),
                },
            })
        }
        Check::Carrier(carrier) => {
            let tag = || Expr::call("typeof", vec![Expr::call("to_variant", vec![raw.clone()])]);
            let mut parts = carrier
                .sql_types()
                .iter()
                .map(|name| equal(tag(), literal((*name).into())));
            let first = parts.next().ok_or("carrier has no SQL type")?;
            parts.fold(first, |left, right| {
                node(Expression {
                    meta: Metadata::default(),
                    kind: ExpressionKind::Boolean {
                        operator: Operator::Or,
                        left,
                        right,
                    },
                })
            })
        }
        Check::Guarded(guard, check) => {
            // Inside its carrier the VARIANT value is read as that scalar.
            use crate::membership::Carrier;
            let value = match guard.as_ref() {
                Check::Carrier(Carrier::String) => Expr::call("to_varchar", vec![raw.clone()]),
                Check::Carrier(Carrier::Number) => Expr::call("cast_number", vec![raw.clone()]),
                Check::Carrier(Carrier::Instant) => {
                    Expr::call("to_timestamp_tz", vec![raw.clone()])
                }
                _ => raw.clone(),
            };
            node(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Case {
                    branches: vec![crate::formula::Branch {
                        when: build(guard, raw, populations)?,
                        then_value: build(check, &value, populations)?,
                    }],
                    default: literal(false.into()),
                },
            })
        }
        // Every fact of a declared root base carries the base's tag in its
        // fact key: membership reads that tag, not the population.
        // A static union is decomposed into checks on its individual roots.
        // A dynamic set's type alone is conservative and never identifies it.
        Check::Lookup(target @ Type::Base(base @ super::identity::BaseIdentity::Declared(_)))
            if populations.iter().any(|p| p.contains_whole_root(target)) =>
        {
            node(Expression {
                meta: Metadata {
                    shape: Some(crate::formula::ValueShape::Domain(
                        crate::model::FactDomain::Nominal(base.clone()),
                    )),
                    ..Default::default()
                },
                kind: ExpressionKind::Call {
                    name: crate::formula::ValueShape::MATCHES.into(),
                    arguments: vec![raw.clone()],
                },
            })
        }
        Check::Lookup(target) => {
            let population = populations
                .iter()
                .find(|p| &p.target == target)
                .ok_or("membership target has no logical population")?;
            if !population.dynamic && *target == Type::builtin(super::identity::BuiltinKind::Null) {
                return build(&Check::Null { negated: false }, raw, &[]);
            }
            let meta = Metadata {
                physical_type: crate::scalar::ScalarKind::logical(population.kind).ok(),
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
    // Keep the symbolic test even when the value type decides its truth.
    let mut decided = Some(false);
    for (target, population) in targets {
        let check = crate::membership::symbolic(
            &value.value_type,
            &target,
            types,
            population.as_ref().is_some_and(|p| p.dynamic),
        )?;
        decided = match (&check, decided) {
            (Check::Constant(true), _) | (_, Some(true)) => Some(true),
            (Check::Constant(false), any) => any,
            (Check::Null { negated }, _) if value.value_type == *types.require("Null")? => {
                Some(!negated)
            }
            _ => None,
        };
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
                    meta.negated = !meta.negated;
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
    let boolean = types.require("Bool")?;
    let returns = match decided {
        Some(member) => boolean.literal(&(member != negated).into())?,
        None => boolean.clone(),
    };
    Ok(super::BinaryValue {
        expression: finish(expressions),
        source: value.source,
        returns,
        nullable: false,
    })
}
/// Range parameters are declarations, not arbitrary calls or nullable functions.
pub(crate) fn parameter(
    name: &str,
    description: &str,
    value_type: crate::formula::ParameterType,
    physical_type: crate::scalar::ScalarKind,
) -> Result<Expr> {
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
            value_type: Some(value_type),
            physical_type: Some(physical_type),
            ..Default::default()
        },
        kind: ExpressionKind::Parameter { name: name.into() },
    }))
}
