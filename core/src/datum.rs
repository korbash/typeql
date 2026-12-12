//! Values shared by formula, set and SQL kernels.
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::BTreeMap,
    hash::{Hash, Hasher},
};

#[derive(Clone, Debug, Default, Serialize)]
#[serde(untagged)]
pub enum Datum {
    #[default]
    Null,
    Boolean(bool),
    Integer(i64),
    Unsigned(u64),
    Number(f64),
    String(String),
    List(Vec<Datum>),
    Record(BTreeMap<String, Datum>),
}

impl<'de> Deserialize<'de> for Datum {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::{MapAccess, SeqAccess, Visitor};
        struct ReadDatum;
        impl<'de> Visitor<'de> for ReadDatum {
            type Value = Datum;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a scalar, list or record")
            }

            fn visit_unit<E: serde::de::Error>(self) -> Result<Datum, E> {
                Ok(Datum::Null)
            }

            fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<Datum, E> {
                Ok(Datum::Boolean(value))
            }

            fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<Datum, E> {
                Ok(Datum::Integer(value))
            }

            fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<Datum, E> {
                Ok(i64::try_from(value).map_or(Datum::Unsigned(value), Datum::Integer))
            }

            fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<Datum, E> {
                Ok(Datum::Number(value))
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Datum, E> {
                Ok(Datum::String(value.into()))
            }

            fn visit_string<E: serde::de::Error>(self, value: String) -> Result<Datum, E> {
                Ok(Datum::String(value))
            }

            fn visit_bytes<E: serde::de::Error>(self, value: &[u8]) -> Result<Datum, E> {
                std::str::from_utf8(value)
                    .map(|text| Datum::String(text.into()))
                    .map_err(E::custom)
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Datum, A::Error> {
                let mut values = Vec::new();
                while let Some(value) = items.next_element()? {
                    values.push(value);
                }
                Ok(Datum::List(values))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut items: A) -> Result<Datum, A::Error> {
                let mut values = BTreeMap::new();
                while let Some((key, value)) = items.next_entry()? {
                    values.insert(key, value);
                }
                Ok(Datum::Record(values))
            }
        }
        deserializer.deserialize_any(ReadDatum)
    }
}

fn number_bits(value: f64) -> u64 {
    if value == 0.0 {
        0
    } else {
        value.to_bits()
    }
}

impl PartialEq for Datum {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Null, Self::Null) => true,
            (Self::Boolean(a), Self::Boolean(b)) => a == b,
            (Self::Integer(a), Self::Integer(b)) => a == b,
            (Self::Unsigned(a), Self::Unsigned(b)) => a == b,
            (Self::Number(a), Self::Number(b)) => number_bits(*a) == number_bits(*b),
            (Self::String(a), Self::String(b)) => a == b,
            (Self::List(a), Self::List(b)) => a == b,
            (Self::Record(a), Self::Record(b)) => a == b,
            _ => false,
        }
    }
}
impl Eq for Datum {}

impl Hash for Datum {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Self::Null => {}
            Self::Boolean(value) => value.hash(state),
            Self::Integer(value) => value.hash(state),
            Self::Unsigned(value) => value.hash(state),
            Self::Number(value) => number_bits(*value).hash(state),
            Self::String(value) => value.hash(state),
            Self::List(value) => value.hash(state),
            Self::Record(value) => value.hash(state),
        }
    }
}

impl From<bool> for Datum {
    fn from(value: bool) -> Self {
        Self::Boolean(value)
    }
}
impl From<i32> for Datum {
    fn from(value: i32) -> Self {
        Self::Integer(value.into())
    }
}
impl From<i64> for Datum {
    fn from(value: i64) -> Self {
        Self::Integer(value)
    }
}
impl From<u64> for Datum {
    fn from(value: u64) -> Self {
        i64::try_from(value)
            .map(Self::Integer)
            .unwrap_or(Self::Unsigned(value))
    }
}
impl From<usize> for Datum {
    fn from(value: usize) -> Self {
        (value as u64).into()
    }
}
impl From<f64> for Datum {
    fn from(value: f64) -> Self {
        Self::Number(value)
    }
}
impl From<String> for Datum {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}
impl From<&str> for Datum {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}
impl<T: Into<Datum>> From<Option<T>> for Datum {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::Null, Into::into)
    }
}

impl std::fmt::Display for Datum {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Null => f.write_str("null"),
            Self::Boolean(value) => write!(f, "{value}"),
            Self::Integer(value) => write!(f, "{value}"),
            Self::Unsigned(value) => write!(f, "{value}"),
            Self::Number(value) => write!(f, "{value:?}"),
            Self::String(value) => write!(f, "{value:?}"),
            Self::List(values) => write!(f, "{values:?}"),
            Self::Record(values) => write!(f, "{values:?}"),
        }
    }
}

impl Datum {
    pub(crate) fn scalar_builtin(&self) -> Result<&'static str, crate::CoreError> {
        Ok(match self {
            Self::Null => "Null",
            Self::Boolean(_) => "Bool",
            Self::Integer(_) | Self::Unsigned(_) | Self::Number(_) => "Number",
            Self::String(_) => "String",
            Self::List(_) => return Err("unsupported TypeQL literal type list".into()),
            Self::Record(_) => return Err("unsupported TypeQL literal type record".into()),
        })
    }

    pub(crate) fn is_nonfinite(&self) -> bool {
        matches!(self, Self::Number(value) if !value.is_finite())
    }

    /// Proof order on finite numeric values, independent of storage identity.
    pub(crate) fn numeric_order(&self, other: &Self) -> Option<Ordering> {
        fn integer(value: &Datum) -> Option<i128> {
            match value {
                Datum::Integer(v) => Some(i128::from(*v)),
                Datum::Unsigned(v) => Some(i128::from(*v)),
                _ => None,
            }
        }

        fn compare_mixed(int: i128, float: f64) -> Option<Ordering> {
            // Even saturating at i128's limits stays beyond every i64/u64.
            // On a tie with truncation, the signed fraction decides.
            match int.cmp(&(float as i128)) {
                Ordering::Equal => 0.0_f64.partial_cmp(&float.fract()),
                order => Some(order),
            }
        }

        if self.is_nonfinite() || other.is_nonfinite() {
            return None;
        }
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => a.partial_cmp(b),
            (Self::Number(a), b) => Some(compare_mixed(integer(b)?, *a)?.reverse()),
            (a, Self::Number(b)) => compare_mixed(integer(a)?, *b),
            (a, b) => Some(integer(a)?.cmp(&integer(b)?)),
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    pub(crate) fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Integer(value) => Some(*value as f64),
            Self::Unsigned(value) => Some(*value as f64),
            Self::Number(value) => Some(*value),
            _ => None,
        }
    }

    pub(crate) fn positive_integer(&self) -> Option<u64> {
        match self {
            Self::Integer(value) => u64::try_from(*value).ok(),
            Self::Unsigned(value) => Some(*value),
            Self::Number(value)
                if *value >= 1. && *value < u64::MAX as f64 && value.fract() == 0. =>
            {
                Some(*value as u64)
            }
            _ => None,
        }
        .filter(|value| *value > 0)
    }
}

impl Datum {
    pub(crate) fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub(crate) fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Boolean(value) => Some(*value),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proof_order_preserves_integer_precision_and_signed_fractions() {
        use Datum::{Integer, Number, Unsigned};
        let ordered = [
            Number(-f64::MAX),
            Integer(i64::MIN),
            Number(-1.5),
            Integer(-1),
            Number(-0.5),
            Integer(0),
            Number(0.5),
            Integer(1),
            Integer(i64::MAX),
            Unsigned(1 << 63),
            Unsigned((1 << 63) + 1),
            Unsigned(u64::MAX),
            Number(2.0_f64.powi(64)),
            Number(f64::MAX),
        ];
        for (i, a) in ordered.iter().enumerate() {
            for (j, b) in ordered.iter().enumerate() {
                assert_eq!(a.numeric_order(b), Some(i.cmp(&j)), "{a:?} vs {b:?}");
            }
        }
        assert_eq!(Integer(0).numeric_order(&Number(-0.0)), Some(Ordering::Equal));
        assert_eq!(Number(f64::NAN).numeric_order(&Integer(0)), None);
        assert_eq!(Integer(0).numeric_order(&Number(f64::INFINITY)), None);
        assert_eq!(Datum::Null.numeric_order(&Integer(0)), None);
    }

    #[test]
    fn json_numeric_carriers_keep_serde_number_order() {
        let value: Datum =
            serde_json::from_str(r#"{ "values": [1, 9223372036854775808, 1.0] }"#).unwrap();
        assert_eq!(
            value,
            Datum::Record(BTreeMap::from([(
                "values".into(),
                Datum::List(vec![
                    Datum::Integer(1),
                    Datum::Unsigned(i64::MAX as u64 + 1),
                    Datum::Number(1.0),
                ])
            ),]))
        );
    }

    #[test]
    fn storage_roundtrip_preserves_literal_carriers() {
        let value = Datum::Record(BTreeMap::from([(
            "literals".into(),
            Datum::List(vec![
                Datum::Null,
                Datum::Boolean(false),
                Datum::Integer(i64::MIN),
                Datum::Integer(12),
                Datum::Unsigned(u64::MAX),
                Datum::Number(12.0),
                Datum::Number(0.125),
                Datum::String(String::new()),
            ]),
        )]));
        let bytes = crate::storage::canonical_key(&value).unwrap();
        let decoded: Datum = rmp_serde::from_slice(&bytes).unwrap();
        assert_eq!(decoded, value);
        assert_eq!(crate::storage::canonical_key(&decoded).unwrap(), bytes);
    }
}
