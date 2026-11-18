//! Expression syntax is resolved here, after names have become cell inputs.
//! Lua supplies lexical references and never chooses a field or an overload.
use super::*;
mod catalogue;
mod finite;
mod lexical;
mod members;
mod products;
mod rows;
mod sdk;

#[derive(Clone)]
pub(super) struct Expression {
    pub(super) cell: CellId,
    pub(super) facade: u64,
    pub(super) raw: u64,
    pub(super) dtype: String,
    pub(super) project: u64,
    pub(super) source: Option<u64>,
    pub(super) dimension: bool,
    pub(super) method: Option<String>,
    pub(super) namespace: Option<String>,
    pub(super) projection: Option<BTreeMap<String, u64>>,
}
pub(super) fn read(id: u64) -> Result<Value> {
    crate::context::with(|c| c.store.read_definition(id))
}
pub(super) fn project_native_id(id: u64) -> Result<u64> {
    crate::context::with(|c| c.store.project_native_id(id))
}
fn key(id: u64) -> Result<String> {
    Ok(text(&read(id)?["key"])?.into())
}
fn metric_id(value: &Value) -> Result<u64> {
    integer(
        value
            .get("id")
            .or_else(|| value.get("existing"))
            .unwrap_or(&Value::Null),
    )
}
mod calls;
mod construction;
mod expression;
mod operation_calls;
mod special_calls;
mod type_calls;
