//! Explicit semantic subtype declarations for native scalar views.
use super::*;
use crate::lua_boundary::{CallConstruction, LuaArgument, LuaDatum, LuaScalar};

impl Graph {
    pub(super) fn semantic_subtype_call(
        &mut self, syntax: &CallConstruction, callee: Expression, arguments: &[&LuaArgument], recipe: &CellFormula,
    ) -> Result<()> {
        let target = self.expression_for(arguments.first().and_then(|argument| argument.reference())
            .ok_or("semantic_subtype target is missing")?.clone())?;
        let subtype = arguments.get(1).ok_or("semantic_subtype expects a TypeQL type or base model")?;
        let subtype = if let Some(dtype) = subtype.dimension() {
            self.project_type(dtype.clone())?
        } else {
            self.expression_for(subtype.reference().ok_or("semantic_subtype expects a TypeQL type or base model")?.clone())?.dtype
        };
        let subtype = crate::context::with_sets(|sets| sets.combine("intersection", &target.dtype, &subtype))?;
        if crate::context::with_sets(|sets| sets.is_empty(&subtype))? {
            return Err("not a semantic subtype of target".into());
        }
        let original = crate::catalog::metric_data(callee.raw)?;
        let mut refinements = original.true_refinements.clone();
        let preserve_null = !matches!(
            arguments.get(2).and_then(|argument| argument.entries())
                .and_then(|entries| entries.get("s:preserve_null")).and_then(LuaArgument::scalar)
                .and_then(|scalar| scalar.value.as_ref()),
            Some(LuaDatum::Scalar(LuaScalar::Boolean(false)))
        );
        let target = text(&crate::arena::keys(&[json!(crate::catalog::metric_data(target.raw)?.formula)])?[0])?.to_owned();
        refinements.push(crate::model::Refinement { target, subtype, preserve_null });
        let raw = self.clone_formula(callee.raw, &callee.dtype, &json!({"true_refinements":refinements}))?;
        self.expression_result_at(&syntax.site, "", &callee, raw, &callee.dtype, "call", recipe.clone(), None)
    }
}
