//! Pure set operations shared by inference and declaration adapters.
use crate::sets::TypeWire;

pub(crate) fn public_union(
    engine: &TypeWire,
    a: &str,
    b: &str,
    null: &str,
) -> Result<String, crate::CoreError> {
    engine
        .dtype(a)?
        .public_union(&engine.dtype(b)?, &engine.dtype(null)?)?
        .wire_key()
}
pub(crate) fn nonnull(
    engine: &TypeWire,
    dtype: &str,
    null: &str,
) -> Result<String, crate::CoreError> {
    engine
        .dtype(dtype)?
        .without_null(&engine.dtype(null)?)?
        .wire_key()
}
pub(crate) fn product(engine: &TypeWire, a: &str, b: &str) -> Result<String, crate::CoreError> {
    engine.dtype(a)?.product(&engine.dtype(b)?).wire_key()
}
