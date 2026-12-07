//! Set recipes and semantic predicates.
use crate::datum::Datum;
use crate::{semantic_plan::dates::Unit, temporal::Kind};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Hash, Deserialize, Serialize)]
pub(crate) enum Node<T> {
    Empty,
    Any,
    Union {
        parts: Vec<T>,
    },
    Intersection {
        parts: Vec<T>,
    },
    Product {
        left: T,
        right: T,
        fields: Vec<Component<T>>,
    },
    Literal {
        primitive: T,
        value: Datum,
    },
    Refinement {
        parent: T,
        predicate: Predicate,
    },
    Negate {
        parent: T,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(from = "WireComponent<T>")]
pub(crate) struct Component<T = String> {
    pub name: String,
    #[serde(rename = "type")]
    pub dtype: T,
}

#[derive(Deserialize)]
struct WireComponent<T> {
    name: String,
    #[serde(rename = "type")]
    dtype: T,
    // Older saved types include an ordinal path after the field type.
    #[serde(default, rename = "path")]
    _path: Vec<String>,
}

impl<T> From<WireComponent<T>> for Component<T> {
    fn from(wire: WireComponent<T>) -> Self {
        Self { name: wire.name, dtype: wire.dtype }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
pub(crate) enum Predicate {
    Integer,
    Temporal {
        kind: Kind,
        unit: Option<Unit>,
        step: Option<f64>,
    },
    NonZero,
    Text(TextParser),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub(crate) enum TextParser {
    Date,
    Number,
    Integer,
    Time,
    TimeOfDay,
    Bool,
}

impl TextParser {
    pub(crate) const ALL: [Self; 6] = [
        Self::Date, Self::Number, Self::Integer, Self::Time, Self::TimeOfDay, Self::Bool,
    ];

    pub(crate) fn target(self) -> &'static str {
        match self {
            Self::Date => "Date",
            Self::Number => "Number",
            Self::Integer => "Integer",
            Self::Time => "Time",
            Self::TimeOfDay => "TimeOfDay",
            Self::Bool => "Bool",
        }
    }

    pub(crate) fn for_target(
        target: &crate::semantic_plan::Type,
        types: &crate::temporal::Types,
    ) -> Option<Self> {
        Self::ALL.into_iter().find(|parser| types.get(parser.target()) == Some(target))
    }

    pub(crate) fn refinement(self) -> crate::semantic_plan::Type {
        use crate::semantic_plan::{identity::BuiltinKind, Type};
        let parent = match self {
            Self::Integer => Self::Number.refinement(),
            _ => Type::builtin(BuiltinKind::String),
        };
        Type::refined(parent, Predicate::Text(self))
    }

    fn accepts(self, text: &str) -> bool {
        match self {
            Self::Date => {
                text.len() == 10
                    && chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d")
                        .is_ok_and(|date| date.format("%Y-%m-%d").to_string() == text)
            }
            Self::Number | Self::Integer => {
                let text = text.trim();
                text.parse::<f64>().is_ok_and(f64::is_finite)
                    && (self == Self::Number || decimal_is_integral(text))
            }
            Self::Time => crate::temporal::normalize_timestamp(text.trim()).is_some(),
            Self::TimeOfDay => {
                use chrono::{NaiveTime, Timelike};
                let text = text.trim();
                NaiveTime::parse_from_str(text, "%H:%M:%S%.f")
                    .or_else(|_| NaiveTime::parse_from_str(text, "%H:%M"))
                    .is_ok_and(|time| time.nanosecond() < 1_000_000_000)
            }
            Self::Bool => matches!(
                text.to_ascii_lowercase().as_str(),
                "true" | "t" | "yes" | "y" | "on" | "1" | "false" | "f" | "no" | "n" | "off" | "0"
            ),
        }
    }
}

fn decimal_is_integral(text: &str) -> bool {
    let (mantissa, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
    let integral_digits = mantissa.bytes().rev().filter(u8::is_ascii_digit);
    let Ok(exponent) = exponent.parse::<i32>() else {
        return integral_digits.clone().all(|digit| digit == b'0');
    };
    let fraction = mantissa.split_once('.').map_or(0, |(_, digits)| digits.len());
    let fractional_places = (fraction as i64 - i64::from(exponent)).max(0);
    integral_digits.take(fractional_places as usize).all(|digit| digit == b'0')
}

#[test]
fn integer_text_membership_keeps_the_decimal_fraction() {
    assert!(TextParser::Integer.accepts("-20.0"));
    assert!(TextParser::Integer.accepts("2e3"));
    assert!(TextParser::Integer.accepts("1.2e1"));
    assert!(!TextParser::Integer.accepts("9007199254740992.1"));
    assert!(!TextParser::Integer.accepts("1e-500"));
}

impl std::hash::Hash for Predicate {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Self::Temporal { kind, unit, step } => {
                kind.hash(state);
                unit.hash(state);
                step.map(|step| if step == 0. { 0 } else { step.to_bits() })
                    .hash(state);
            }
            Self::Text(parser) => parser.hash(state),
            _ => {}
        }
    }
}

type Result<T> = std::result::Result<T, crate::CoreError>;

impl Predicate {
    pub(crate) fn from_syntax(
        predicate: Option<&str>,
        temporal: Option<&str>,
        unit: Option<&str>,
        step: Option<f64>,
    ) -> Result<Self> {
        match predicate {
            Some("integer") => return Ok(Self::Integer),
            Some("nonzero") => return Ok(Self::NonZero),
            _ => {}
        }
        let kind = match temporal {
            Some("instant") => Kind::Instant,
            Some("duration") => Kind::Duration,
            Some("calendar") => Kind::Calendar,
            _ => return Err("unknown dimension refinement".into()),
        };
        if step.is_some_and(|step| !step.is_finite()) {
            return Err("dimension refinement step must be finite".into());
        }
        Ok(Self::Temporal {
            kind,
            unit: unit
                .filter(|unit| !unit.is_empty())
                .map(Unit::parse)
                .transpose()?,
            step,
        })
    }
}

impl<T> Node<T> {
    pub(crate) fn tag(&self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Any => "any",
            Self::Union { .. } => "union",
            Self::Intersection { .. } => "intersection",
            Self::Product { .. } => "product",
            Self::Literal { .. } => "literal",
            Self::Refinement { .. } => "refinement",
            Self::Negate { .. } => "not",
        }
    }

    pub(crate) fn try_map_refs<U>(self, mut map: impl FnMut(T) -> Result<U>) -> Result<Node<U>> {
        Ok(match self {
            Self::Empty => Node::Empty,
            Self::Any => Node::Any,
            Self::Union { parts } => Node::Union {
                parts: parts.into_iter().map(map).collect::<Result<_>>()?,
            },
            Self::Intersection { parts } => Node::Intersection {
                parts: parts.into_iter().map(map).collect::<Result<_>>()?,
            },
            Self::Product {
                left,
                right,
                fields,
            } => Node::Product {
                left: map(left)?,
                right: map(right)?,
                fields: fields
                    .into_iter()
                    .map(|field| {
                        Ok(Component {
                            name: field.name,
                            dtype: map(field.dtype)?,
                        })
                    })
                    .collect::<Result<_>>()?,
            },
            Self::Literal { primitive, value } => Node::Literal {
                primitive: map(primitive)?,
                value,
            },
            Self::Refinement { parent, predicate } => Node::Refinement {
                parent: map(parent)?,
                predicate,
            },
            Self::Negate { parent } => Node::Negate {
                parent: map(parent)?,
            },
        })
    }
}

pub(crate) fn accepts(predicate: Predicate, number: Option<f64>, text: Option<&str>) -> bool {
    let unit = match predicate {
        Predicate::NonZero => return number.is_some_and(|value| value.is_finite() && value != 0.0),
        Predicate::Text(parser) => return text.is_some_and(|value| parser.accepts(value)),
        Predicate::Integer => {
            return number.is_some_and(|value| value.is_finite() && value.fract() == 0.);
        }
        Predicate::Temporal {
            kind: Kind::Duration | Kind::Calendar,
            step,
            ..
        } => {
            return number.is_some_and(|value| {
                value.is_finite() && step.is_none_or(|step| value % step == 0.)
            });
        }
        Predicate::Temporal {
            kind: Kind::Instant,
            unit,
            ..
        } => unit,
    };
    let Some(parts) = text.and_then(crate::temporal::timestamp_parts) else {
        return false;
    };
    let Some(unit) = unit else { return true };
    if parts.fraction != 0. {
        return false;
    }
    if unit == Unit::Second {
        return true;
    }
    if parts.second != 0 {
        return false;
    }
    if unit == Unit::Minute {
        return true;
    }
    if parts.minute != 0 {
        return false;
    }
    if unit == Unit::Hour {
        return true;
    }
    if parts.hour != 0 {
        return false;
    }
    if unit == Unit::Day {
        return true;
    }
    if unit == Unit::Week {
        let shifts = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
        let year = parts.year - if parts.month < 3 { 1 } else { 0 };
        return (year + year / 4 - year / 100
            + year / 400
            + shifts[parts.month as usize - 1]
            + parts.day)
            % 7
            == 1;
    }
    parts.day == 1
        && match unit {
            Unit::Month => true,
            Unit::Quarter => (parts.month - 1) % 3 == 0,
            Unit::Year => parts.month == 1,
            _ => false,
        }
}

#[cfg(test)]
mod tests {
    use crate::semantic_plan::{identity::BuiltinKind, Type};

    #[test]
    fn inclusion_distinguishes_nominal_carriers_and_product_roles() {
        let nominal = |name: &str| {
            Type::Base(crate::semantic_plan::identity::BaseIdentity::Declared(
                crate::semantic_plan::identity::NominalDeclKey {
                    namespace: "proofs".into(),
                    name: name.into(),
                },
            ))
        };
        let (a, b, c) = (nominal("A"), nominal("B"), nominal("C"));
        let ab = a.union(&b).unwrap();
        let bc = b.union(&c).unwrap();
        let ac = a.union(&c).unwrap();
        let equal = |left: &Type, right: &Type| {
            left.subtype(right).unwrap() && right.subtype(left).unwrap()
        };
        assert!(equal(&ab.intersection(&bc).unwrap(), &b));
        assert!(equal(&a.union(&a).unwrap(), &a));
        assert!(a.disjoint(&b).unwrap());
        assert!(a.subtype(&ab).unwrap());
        assert!(!Type::any().subtype(&ab.union(&c).unwrap()).unwrap());
        assert!(a.product(&b).subtype(&ac.product(&bc)).unwrap());
        assert!(!a.product(&b).subtype(&a).unwrap());
        assert!(a.product(&b).disjoint(&b.product(&a)).unwrap());
        assert!(equal(
            &ab.product(&c)
                .intersection(&a.product(&c).negate())
                .unwrap(),
            &b.product(&c)
        ));
        assert!(a.intersection(&a.negate()).unwrap().is_empty().unwrap());
        let boolean = Type::builtin(BuiltinKind::Bool);
        let true_type = boolean.literal(&true.into()).unwrap();
        let false_type = boolean.literal(&false.into()).unwrap();
        assert!(equal(&true_type.union(&false_type).unwrap(), &boolean));
        assert!(equal(
            &boolean.intersection(&true_type.negate()).unwrap(),
            &false_type
        ));
        let null = Type::builtin(BuiltinKind::Null);
        let unit = Type::builtin(BuiltinKind::Unit);
        assert!(!unit.subtype(&boolean.union(&null).unwrap()).unwrap());
        let number = Type::builtin(BuiltinKind::Number);
        let string = Type::builtin(BuiltinKind::String);
        let named = |value: &Type| {
            Type::named_product(&[
                    ("amount".into(), value.clone()),
                    ("currency".into(), string.clone()),
                ])
                .unwrap()
        };
        let money = named(&number);
        let partial = named(&number.union(&null).unwrap());
        assert!(money.subtype(&partial).unwrap());
        assert!(!partial.subtype(&money).unwrap());
        assert!(equal(
            &partial.intersection(&money.negate()).unwrap(),
            &named(&null)
        ));
    }

    #[test]
    fn product_shortcuts_match_semantic_subtyping() {
        let a = Type::builtin(BuiltinKind::String);
        let b = Type::builtin(BuiltinKind::Number);
        let union = a.union(&b).unwrap();
        let product = |left: &Type, right: &Type, schema: &str| {
            let fields = if schema.is_empty() {
                vec![]
            } else {
                vec![super::Component {
                    name: schema.into(),
                    dtype: left.clone(),
                }]
            };
            Type::from(super::Node::Product {
                left: left.clone(),
                right: right.clone(),
                fields,
            })
        };
        let empty = Type::empty();
        let mut roots = vec![
            empty.clone(),
            Type::any(),
            a.clone(),
            b.clone(),
            union.clone(),
        ];
        for (left, right, schema) in [
            (&a, &a, ""),
            (&union, &a, ""),
            (&empty, &a, ""),
            (&a, &a, "named"),
            (&empty, &b, "named"),
        ] {
            roots.push(product(left, right, schema));
        }
        for a in &roots {
            for b in &roots {
                assert_eq!(
                    a.subtype(b).unwrap(),
                    a.intersection(&b.negate()).unwrap().is_empty().unwrap()
                );
                assert_eq!(
                    a.disjoint(b).unwrap(),
                    a.intersection(b).unwrap().is_empty().unwrap()
                );
            }
        }
    }
}
