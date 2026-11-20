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
    dtype: &str,
    name: &str,
) -> Result<(), crate::CoreError> {
    if accepted.contains(&kind) {
        Ok(())
    } else {
        Err(format!("{name} is not available for metric type {dtype}").into())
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
    actual_kind: Kind,
    expected_kind: Kind,
    display_names: bool,
) -> Result<(), crate::CoreError> {
    if !is_null && expected_kind != Kind::Any && expected_kind != actual_kind {
        let actual_name = if display_names {
            actual_kind.as_str()
        } else {
            ""
        };
        let expected_name = if display_names {
            expected_kind.as_str()
        } else {
            ""
        };
        return Err(format!(
            "literal type {actual_name} is incompatible with expected {expected_name}"
        )
        .into());
    }
    Ok(())
}
