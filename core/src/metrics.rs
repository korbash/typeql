//! Metric shape and scalar argument validation shared by saved kernels.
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
    kind: &str,
    accepted: &[&str],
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
    a: &str,
    b: &str,
    left: &str,
    right: &str,
    name: &str,
) -> Result<(), crate::CoreError> {
    if !matches!(a, "any" | "null") && !matches!(b, "any" | "null") && a != b {
        Err(format!("{name} received incompatible metric types {left} and {right}").into())
    } else {
        Ok(())
    }
}

pub(crate) fn require_literal(
    is_null: bool,
    actual_kind: &str,
    expected_kind: Option<&str>,
    actual_name: &str,
    expected_name: &str,
) -> Result<(), crate::CoreError> {
    if !is_null && expected_kind.is_some_and(|kind| kind != "any" && kind != actual_kind) {
        return Err(format!(
            "literal type {actual_name} is incompatible with expected {expected_name}"
        )
        .into());
    }
    Ok(())
}
