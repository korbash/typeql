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
        let basic=crate::semantic_plan::basic::method(name,&kind,args.len());
        let (operation, options) = if let Some(basic)=basic {
            if basic.default_zero && args.is_empty() {args=vec![json!({"kind":"number","value":0})];}
            basic.operation.transport()
        } else {match name {
            "top" => {
                let entries = arguments.first().and_then(|argument| argument.entries()).ok_or("top expects options")?;
                args.clear();
                for name in ["s:by", "s:other"] {
                    let entry = entries.get(name);
                    args.push(if let Some(reference) = entry.and_then(LuaArgument::reference) {
                        json!({"handle":self.expression_for(reference.clone())?.raw})
                    } else {
                        json!(entry.and_then(LuaArgument::scalar).cloned().unwrap_or_else(ScalarSyntax::null))
                    });
                }
                let limit = entries.get("s:limit").and_then(LuaArgument::scalar).and_then(|value| value.datum().as_u64()).unwrap_or(10);
                ("top", json!({"limit":limit}))
            }
            "row_number" | "lag" => {
                let entries = arguments.first().and_then(|argument| argument.entries());
                let get = |key| entries.and_then(|entries| entries.get(key));
                let flatten = |value: Option<&LuaArgument>| -> Result<Vec<Value>> {
                    let mut values = Vec::new();
                    if let Some(value) = value {
                        if value.reference().is_some() { values.push(value); }
                        else if let Some(entries) = value.entries() { values.extend(entries.values()); }
                    }
                    values.into_iter().map(|value| {
                        let reference = value.reference().ok_or("ordering requires a metric")?;
                        Ok(json!({"handle":self.expression_for(reference.clone())?.raw}))
                    }).collect()
                };
                let partition = flatten(get("s:partition_by"))?;
                let ordering = flatten(get("s:order_by"))?;
                args.clear();
                let offset = get("s:offset").and_then(LuaArgument::scalar).map(ScalarSyntax::datum);
                ("window", json!({"window":name,"partition":partition,"ordering":ordering,"offset":offset}))
            }
            _ => return Err(format!("unimplemented method {name}").into()),
        }};
        let public_args = arguments.iter().filter_map(|argument| {
            use crate::metric_operation::PublicArgument;
            if let Some(reference) = argument.reference() {
                self.expression_for(reference.clone()).ok().map(|value| PublicArgument::Typed { dtype: value.dtype })
            } else if let Some(value) = argument.scalar() {
                if let Some(dtype) = &value.dtype {
                    self.project_type(dtype.clone()).ok().map(|dtype| PublicArgument::Typed { dtype })
                } else {
                    Some(PublicArgument::Literal { kind: value.kind.name().into(), value: value.datum() })
                }
            } else { None }
        }).collect::<Vec<_>>();
        let response = crate::metric_operation::apply(
            crate::metric_operation::Operation::parse(operation)?,
            callee.raw,
            &args,
            &options,
            &semantics,
            Some(crate::metric_operation::PublicOperation {
                receiver: callee.dtype.clone(),
                name: name.into(),
                arguments: public_args,
                precision: (name == "round").then(|| {
                    arguments
                        .first()
                        .and_then(|argument| argument.scalar()).map(ScalarSyntax::datum)
                        .unwrap_or(json!(0))
                }),
                literal_type: None,
                literal_null: None,
            }),
        )?;
        let raw = integer(&response["id"])?;
        let dtype = response["public"]["value"]["returns"]
            .as_str()
            .unwrap_or(&callee.dtype);
        self.expression_result_at(&syntax.site, "", &callee, raw, dtype, "call", recipe.clone(), None)
    }
}
