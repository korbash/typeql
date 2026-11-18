//! Logical inverse navigation needs the owned relation kernel in migration 5.2.
use super::*;
impl Graph {
    pub(super) fn inverse_call(
        &mut self,
        _record: &Value,
        _callee: &Expression,
        _arguments: &[Value],
        _inputs: Vec<CellId>,
        _syntax: Value,
    ) -> Result<()> {
        Err("inverse navigation requires the owned inverse/relation kernel (migration 5.2)".into())
    }
}
