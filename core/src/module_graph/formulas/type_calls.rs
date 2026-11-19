//! Temporal, row and explicit type methods.
use super::*;
use crate::lua_boundary::{CallConstruction, LuaArgument};
impl Graph {
    pub(super) fn type_call(
        &mut self,
        syntax: &CallConstruction,
        callee: Expression,
        arguments: &[&LuaArgument],
        recipe: &CellFormula,
    ) -> Result<()> {
        let method = callee.method.clone().ok_or("missing method name")?;
        let name = method.as_str();
        if matches!(
            name,
            "filter" | "assign" | "drop" | "rename" | "alias" | "nest"
        ) {
            return self.row_call(syntax, &callee, arguments, recipe);
        }
        self.operation_call(syntax, callee, arguments, recipe)
    }
}
