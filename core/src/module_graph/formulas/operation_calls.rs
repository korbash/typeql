//! Builtin operation arguments, grouping and type results.
use super::*;
use crate::lua_boundary::{CallConstruction, LuaArgument, ScalarSyntax};
impl Graph {
    pub(super) fn operation_call(
        &mut self,
        syntax: &CallConstruction,
        mut callee: Expression,
        arguments: &[&LuaArgument],
        recipe: &CellFormula,
    ) -> Result<()> {
        let method = callee.method.clone().ok_or("missing method name")?;
        let name = method.as_str();

        let mut args = Vec::new();
        let parent = crate::catalog::metric_data(callee.raw)?;
        if crate::context::with(|c| c.catalog.borrow().sources.key(parent.source_id))? == "unit" {
            for reference in arguments.iter().filter_map(|argument| argument.reference()) {
                let peer = self.expression_for(reference.clone())?;
                let raw = crate::catalog::metric_data(peer.raw)?;
                if crate::context::with(|c| c.catalog.borrow().sources.key(raw.source_id))?
                    != "unit"
                {
                    callee.raw = self.clone_formula(
                        callee.raw,
                        &callee.dtype,
                        &json!({"source":raw.source(),"project_id":raw.project_id}),
                    )?;
                    break;
                }
            }
        }
        for argument in arguments {
            args.push(if let Some(reference) = argument.reference() {
                json!({"handle":self.expression_for(reference.clone())?.raw})
            } else if let Some(value) = argument.scalar() {
                if value.dtype.is_some() { json!({"handle":self.literal(value, &callee)?.0}) } else { json!(value) }
            } else {
                json!({"kind":null,"value":null})
            });
        }
        let mut semantics = self.semantics()?;
        semantics["left"] = json!(callee.dtype);
        let kind = storage(&callee.dtype)?["kind"]
            .as_str()
            .unwrap_or("any")
            .to_owned();
        let basic = crate::semantic_plan::basic::method(name, &kind, args.len())
            .ok_or_else(|| format!("unimplemented method {name}"))?;
        if basic.default_zero && args.is_empty() {
            args.push(json!({"kind":"number","value":0}));
        }
        let (operation, options) = basic.operation.transport();
        let response = crate::metric_operation::apply(
            crate::metric_operation::Operation::parse(operation)?,
            callee.raw,
            &args,
            &options,
            &semantics,
            Some(crate::metric_operation::PublicOperation {
                name: name.into(),
                precision: (name == "round").then(|| {
                    arguments
                        .first()
                        .and_then(|argument| argument.scalar()).map(ScalarSyntax::datum)
                        .unwrap_or(json!(0))
                }),
            }),
        )?;
        let raw = integer(&response["id"])?;
        let dtype = response["public"]["value"]["returns"]
            .as_str()
            .unwrap_or(&callee.dtype);
        self.expression_result_at(&syntax.site, "", &callee, raw, dtype, "call", recipe.clone(), None)
    }
}
