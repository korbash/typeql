//! Scalar carriers shared by column binding, projection and dialect lowering.
use super::{Result, Sql, StorageKind};
pub(crate) use crate::model::PhysicalType;
use crate::semantic_plan::{dates::Unit, identity::BuiltinKind, Type};
use crate::sets::{Node, Predicate};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Conversion {
    Exact,
    Lossy,
    Fallible,
}

impl PhysicalType {
    pub(crate) fn logical(dtype: &Type) -> Result<Self> {
        let dtype = dtype.without_null(&Type::builtin(BuiltinKind::Null))?;
        let kind = dtype.storage_kind()?;
        if kind == StorageKind::Number {
            let integer = Type::refined(Type::builtin(BuiltinKind::Number), Predicate::Integer);
            return Ok(if dtype.subtype(&integer)? {
                Self::Int
            } else {
                Self::Decimal
            });
        }
        if kind == StorageKind::DateTime && date_only(&dtype) {
            return Ok(Self::Date);
        }
        Self::storage(kind)
    }

    pub(super) fn storage(kind: StorageKind) -> Result<Self> {
        Ok(match kind {
            StorageKind::Boolean => Self::Bool,
            StorageKind::Number => Self::Decimal,
            StorageKind::String | StorageKind::Null => Self::Text,
            StorageKind::Date => Self::Date,
            StorageKind::DateTime => Self::Timestamp,
            StorageKind::Time => Self::Time,
            StorageKind::Any => Self::Variant,
            _ => return Err(format!("no SQL type for {kind}").into()),
        })
    }

    pub(crate) fn projection(self) -> &'static str {
        match self {
            Self::Bool => "boolean",
            Self::Int => "integer",
            Self::Decimal => "number",
            Self::Double => "double",
            Self::Text => "string",
            Self::Date => "date",
            Self::Timestamp => "datetime",
            Self::Time => "time",
            Self::Variant => "any",
        }
    }

    pub(super) fn from_projection(name: &str) -> Option<Self> {
        match name {
            "integer" => Some(Self::Int),
            "double" => Some(Self::Double),
            _ => Self::storage(StorageKind::from_name(name)?).ok(),
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Bool => "BOOLEAN",
            Self::Int => "NUMBER(38,0)",
            Self::Decimal => "DECFLOAT",
            Self::Double => "DOUBLE",
            Self::Text => "VARCHAR",
            Self::Date => "DATE",
            Self::Timestamp => "TIMESTAMP_TZ",
            Self::Time => "TIME",
            Self::Variant => "VARIANT",
        }
    }

    pub(super) fn conversion(self, target: Self) -> Conversion {
        use Conversion::*;
        use PhysicalType::*;
        match (self, target) {
            (a, b) if a == b => Exact,
            (_, Variant) | (Int, Decimal) | (Date, Timestamp) | (Bool, Int) => Exact,
            (Int | Decimal, Double) | (Decimal | Double, Int) | (Timestamp, Date) => Lossy,
            (Int | Decimal | Double | Bool | Date | Timestamp | Time | Variant, Text) => Exact,
            _ => Fallible,
        }
    }

    pub(super) fn common(self, other: Self) -> Self {
        match (self, other) {
            (left, right) if left == right => left,
            (Self::Int, Self::Decimal) | (Self::Decimal, Self::Int) => Self::Decimal,
            (Self::Date, Self::Timestamp) | (Self::Timestamp, Self::Date) => Self::Timestamp,
            _ => Self::Variant,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum CastPolicy {
    Exact,
    /// The table declaration or a preceding logical check supplies the type.
    Proven,
    /// A previously tested discriminator selects this stored payload.
    Discriminated,
    /// A public conversion of a caller-supplied value can return Null.
    Nullable,
}

pub(super) fn convert(
    value: &Sql,
    source: PhysicalType,
    target: PhysicalType,
    policy: CastPolicy,
) -> Result<Sql> {
    let conversion = source.conversion(target);
    if source == target {
        return Ok(value.to_owned());
    }
    if matches!(policy, CastPolicy::Exact) && conversion != Conversion::Exact {
        return Err(format!(
            "no exact SQL conversion from {} to {}",
            source.name(),
            target.name()
        )
        .into());
    }
    let op = if target == PhysicalType::Variant {
        super::relation::ValueOp::Variant
    } else {
        super::relation::ValueOp::Cast {
            source,
            target,
            policy,
        }
    };
    Ok(Sql::value(op, [value.clone()]))
}

pub(super) fn cast_scalar(
    value: &Sql,
    source: PhysicalType,
    target: PhysicalType,
    policy: CastPolicy,
) -> Sql {
    let name = target.name();
    match (target, policy) {
        (PhysicalType::Timestamp, _) if source == PhysicalType::Date => {
            sql!(
                "TO_TIMESTAMP_TZ(TO_CHAR(",
                value,
                ", 'YYYY-MM-DD') || 'T00:00:00+00:00')"
            )
        }
        (PhysicalType::Text, _) if source == PhysicalType::Timestamp => sql!(
            "TO_CHAR(CONVERT_TIMEZONE('UTC', ",
            value,
            r###"), 'YYYY-MM-DD"T"HH24:MI:SS.FF9"Z"')"###
        ),
        (PhysicalType::Text, _) if source == PhysicalType::Date => {
            sql!("TO_CHAR(", value, ", 'YYYY-MM-DD')")
        }
        (PhysicalType::Decimal, CastPolicy::Nullable) if source == PhysicalType::Text => {
            sql!("TRY_TO_DECFLOAT(", value, ")")
        }
        (PhysicalType::Decimal, CastPolicy::Nullable) => {
            sql!("TRY_TO_DECFLOAT(TO_VARCHAR(", value, "))")
        }
        (PhysicalType::Variant, _) => sql!("TO_VARIANT(", value, ")"),
        (_, CastPolicy::Nullable) => sql!("TRY_CAST(TO_VARCHAR(", value, ") AS ", name, ")"),
        _ => sql!("CAST(", value, " AS ", name, ")"),
    }
}

fn date_only(dtype: &Type) -> bool {
    match dtype.set_node() {
        Some(Node::Literal { primitive, .. }) => date_only(primitive),
        Some(Node::Union { parts }) => parts.iter().all(date_only),
        Some(Node::Intersection { parts }) => parts.iter().any(date_only),
        _ => matches!(
            dtype.predicate(),
            Some(Predicate::Temporal {
                unit: Some(Unit::Day | Unit::Week | Unit::Month | Unit::Quarter | Unit::Year),
                ..
            })
        ),
    }
}
