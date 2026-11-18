//! Temporal, row and explicit type methods.
use super::*;
use crate::lua_boundary::{CallConstruction, LuaArgument, ScalarSyntax};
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
        if name == "literal" {
            let mut literal = arguments.first().and_then(|argument| argument.scalar()).cloned().unwrap_or_else(ScalarSyntax::null);
            if let Some(dimension) = arguments.get(1).and_then(|argument| argument.dimension()) {
                literal.dtype = Some(dimension.clone());
            }
            let (raw, dtype, _) = self.literal(&literal, &callee)?;
            return self.expression_result_at(&syntax.site, "", &callee, raw, &dtype, "call", recipe.clone(), None);
        }
        if name == "as_type" {
            let argument = arguments.first().ok_or("as_type expects a dimension")?;
            let target = if let Some(dimension) = argument.dimension() {
                self.project_type(dimension.clone())?
            } else if let Some(reference) = argument.reference() {
                self.expression_for(reference.clone())?.dtype
            } else {
                return Err("as_type expects a dimension".into());
            };
            let mut semantics = self.semantics()?;
            semantics["method"] = json!("cast_type");
            semantics["left"] = json!(callee.dtype);
            semantics["right"] = json!(target);
            if let Some(reference) = argument.reference() {
                let spec = read(self.expression_for(reference.clone())?.facade)?;
                semantics["declared_parent"] = json!(spec["owner"]["declared_parent"].is_u64());
                semantics["target_name"] = spec["name"].clone();
            }
            let dtype = crate::set_requests::evaluate(&semantics)?["value"]
                .as_str()
                .ok_or("missing cast result")?
                .to_owned();
            let raw = self.clone_formula(callee.raw, &dtype, &Value::Null)?;
            return self.expression_result_at(&syntax.site, "", &callee, raw, &dtype, "call", recipe.clone(), None);
        }
        self.operation_call(syntax, callee, arguments, recipe)
    }
}
