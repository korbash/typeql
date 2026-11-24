//! Metric shape and scalar argument validation shared by saved kernels.
use crate::storage_kind::StorageKind as Kind;

pub(crate) fn require_scalar(
    shape: crate::model::MetricShape,
    name: &str,
) -> Result<(), crate::CoreError> {
    if shape == crate::model::MetricShape::Scalar {
        Ok(())
    } else {
        Err(format!("{name} expects a scalar metric").into())
    }
}
pub(crate) fn require_kind(
    kind: Kind,
    accepted: &[Kind],
    dtype: &crate::semantic_plan::Type,
    name: &str,
) -> Result<(), crate::CoreError> {
    if accepted.contains(&kind) {
        Ok(())
    } else {
        Err(format!(
            "{name} is not available for metric type {}",
            dtype.presentation()?
        )
        .into())
    }
}
pub(crate) fn require_compatible(
    left: Kind,
    right: Kind,
    name: &str,
) -> Result<(), crate::CoreError> {
    if !matches!(left, Kind::Any | Kind::Null)
        && !matches!(right, Kind::Any | Kind::Null)
        && left != right
    {
        Err(format!("{name} received incompatible metric types {left} and {right}").into())
    } else {
        Ok(())
    }
}

pub(crate) fn require_literal(
    is_null: bool,
    (actual_kind, actual): (Kind, &crate::semantic_plan::Type),
    (expected_kind, expected): (Kind, &crate::semantic_plan::Type),
) -> Result<(), crate::CoreError> {
    if !is_null && expected_kind != Kind::Any && expected_kind != actual_kind {
        return Err(format!(
            "literal type {} is incompatible with expected {}",
            actual.presentation()?,
            expected.presentation()?
        )
        .into());
    }
    Ok(())
}

/// Order operations (`lt`, `le`, `gt`, `ge`, `min`, `max`, `order_by`) accept
/// only one ordered scalar family; Null is skipped (§3.4).
pub(crate) fn require_ordered(
    dtype: &crate::semantic_plan::Type,
    name: &str,
    types: &crate::temporal::Types,
) -> Result<(), crate::CoreError> {
    let value = dtype.without_null(types.require("Null")?)?;
    if value.is_empty()? {
        return Ok(());
    }
    for family in ["Number", "String", "Time", "TimeOfDay", "Duration"] {
        if value.subtype(types.require(family)?)? {
            return Ok(());
        }
    }
    Err(format!(
        "{name} requires an ordered scalar type, got {}",
        value.qualified()?
    )
    .into())
}

/// A comparison needs operands that can hold the same fact. Nominal references
/// and other mixed carriers are checked by their types, not by a storage kind.
pub(crate) fn require_comparable(
    (left_kind, left): (Kind, &crate::semantic_plan::Type),
    (right_kind, right): (Kind, &crate::semantic_plan::Type),
    name: &str,
    types: &crate::temporal::Types,
) -> Result<(), crate::CoreError> {
    require_compatible(left_kind, right_kind, name)?;
    let null = types.require("Null")?;
    let (left, right) = (left.without_null(null)?, right.without_null(null)?);
    if left_kind != right_kind
        && (left_kind == Kind::Any || right_kind == Kind::Any)
        && !left.is_empty()?
        && !right.is_empty()?
        && left.disjoint(&right)?
    {
        return Err(format!(
            "{name} received incompatible metric types {} and {}",
            left.qualified()?,
            right.qualified()?
        )
        .into());
    }
    Ok(())
}
