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
