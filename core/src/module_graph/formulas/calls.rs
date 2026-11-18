//! Symbolic calls are lowered once, with explicit method and receiver inputs.
use super::*;
use crate::lua_boundary::{CallConstruction, CompoundArgument, LuaArgument};
use crate::storage::CellInput;

impl Graph {
    pub(in crate::module_graph) fn call(&mut self, syntax: CallConstruction, foreign: bool) -> Result<()> {
        if foreign {
            return self.constructor_error(&syntax.site, "", "value belongs to another project".into());
        }
        for argument in &syntax.arguments { self.seed_argument(argument)?; }
        let callee = match self.expression_for(syntax.callee.clone()) {
            Ok(callee) => Some(callee),
            Err(CoreError::Invalid(_)) => None,
            Err(error) => return Err(error),
        };
        let mut arguments = syntax.arguments.iter().collect::<Vec<_>>();
        if let Some(callee) = &callee {
            if syntax.builtin.is_none() && !syntax.receiver_argument_normalized && callee.method.is_some() {
                if let Some(input) = arguments.first().and_then(|argument| argument.reference().or_else(|| argument.dimension())) {
                    let same_receiver = self.expression_for(input.clone()).is_ok_and(|peer| peer.facade == callee.facade)
                        || self.declaration_operand(input.clone(), false)? == callee.cell;
                    if same_receiver { arguments.remove(0); }
                }
            }
        }
        let recipe = self.call_recipe(&syntax, callee.as_ref(), &arguments)?;
        let outcome = match callee {
            Some(callee) => self.call_native(&syntax, callee, &arguments, &recipe),
            None => Ok(false),
        };
        match outcome {
            Ok(true) => (),
            Ok(false) | Err(CoreError::Invalid(_)) => self.complete_expression(&syntax.site, "", recipe)?,
            Err(error) => return Err(error),
        }
        if syntax.site.raw_result {
            match self.raw_projection(&syntax.site.reference) {
                Ok(()) | Err(CoreError::Invalid(_)) => (),
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn call_recipe(&self, syntax: &CallConstruction, callee: Option<&Expression>, arguments: &[&LuaArgument]) -> Result<CellFormula> {
        let receiver = self.formula_operand(syntax.callee.clone())?;
        let method = callee.and_then(|value| value.method.as_deref());
        if method == Some("case") { return self.case_formula(receiver, arguments); }
        let mut inputs = vec![receiver];
        let mut values = Vec::new();
        for (index, argument) in arguments.iter().enumerate() {
            if index == 0 && matches!(method, Some("asof" | "inverse")) {
                inputs.push(self.scalar_argument(argument)?);
                values.push(json!({"input":1}));
            } else {
                values.push(self.argument_recipe(argument, &mut inputs)?);
            }
        }
        let literals = match syntax.builtin.as_deref() {
            Some("filter") => json!({"method":"filter","arguments":values}),
            Some(builtin) => json!({"builtin":builtin,"arguments":values,"options":self.builtin_options(syntax)?}),
            None => json!({"method":method,"arguments":values}),
        };
        Ok(CellFormula { operation: "call".into(), inputs: inputs.into_iter().map(CellInput::Cell).collect(), literals })
    }

    fn builtin_options(&self, syntax: &CallConstruction) -> Result<Value> {
        let Some(options) = &syntax.options else { return Ok(Value::Null); };
        let mut value = serde_json::Map::new();
        if let Some(call) = &options.call { value.insert("call".into(), json!(call)); }
        if let Some(returns) = &options.returns { value.insert("returns".into(), json!(self.project_type(returns.clone())?)); }
        Ok(Value::Object(value))
    }

    fn call_native(&mut self, syntax: &CallConstruction, callee: Expression, arguments: &[&LuaArgument], recipe: &CellFormula) -> Result<bool> {
        if let Some(builtin) = syntax.builtin.as_deref() {
            if builtin == "filter" { return Ok(false); }
            let mut args = Vec::new();
            for argument in arguments {
                args.push(if let Some(reference) = argument.reference() {
                    json!({"handle":self.expression_for(reference.clone())?.raw})
                } else if let Some(value) = argument.scalar() {
                    if value.dtype.is_some() { json!({"handle":self.literal(value, &callee)?.0}) } else { json!(value) }
                } else {
                    return Err("expected call argument".into());
                });
            }
            let mut semantics = self.semantics()?;
            semantics["left"] = json!(callee.dtype);
            let response = crate::metric_operation::apply(
                crate::metric_operation::Operation::parse(builtin)?, callee.raw, &args,
                &self.builtin_options(syntax)?, &semantics, None,
            )?;
            let raw = metric_id(&response)?;
            let dtype = crate::catalog::metric_data(raw)?.returns.clone();
            self.expression_result_at(&syntax.site, "", &callee, raw, &dtype, "call", recipe.clone(), None)?;
            return Ok(true);
        }
        let Some(method) = callee.method.as_deref() else { return Ok(false); };
        if callee.raw == 0
            || method == "contains" && self.range_parameter(&callee)?
            || matches!(method, "at" | "asof" | "inverse" | "coalesce" | "case" | "choose" | "is" | "is_not" | "cube" | "parameter")
            || crate::semantic_plan::aggregate::is_method(method) || crate::semantic_plan::dates::is_method(method)
        {
            return Ok(false);
        }
        match method {
            "keys" => self.keys_call(syntax, &callee, arguments, recipe),
            "semantic_subtype" => self.semantic_subtype_call(syntax, callee, arguments, recipe),
            _ => self.type_call(syntax, callee, arguments, recipe),
        }?;
        Ok(true)
    }

    pub(super) fn seed_argument(&self, argument: &LuaArgument) -> Result<()> {
        let nodes = match argument {
            LuaArgument::Reference(value) => value.sets.as_ref(),
            LuaArgument::Dimension(value) => value.sets.as_ref(),
            LuaArgument::Compound(CompoundArgument::Declaration { sets, .. }) => sets.as_ref(),
            LuaArgument::Compound(CompoundArgument::Table { entries }) => {
                for entry in entries.values() { self.seed_argument(entry)?; }
                None
            }
            LuaArgument::Compound(CompoundArgument::Fields { entries }) => {
                for entry in entries { self.seed_argument(&entry.value)?; }
                None
            }
            LuaArgument::Scalar(_) => None,
        };
        if let Some(nodes) = nodes {
            crate::context::with_sets(|engine| {
                for node in &nodes.nodes { engine.insert(node.clone())?; }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Serializes literal syntax for a saved recipe and puts references in its input list.
    pub(super) fn argument_recipe(&self, argument: &LuaArgument, inputs: &mut Vec<CellId>) -> Result<Value> {
        Ok(match argument {
            LuaArgument::Reference(value) => {
                inputs.push(self.formula_operand(value.reference.clone())?);
                json!({"input":inputs.len()-1})
            }
            LuaArgument::Dimension(value) => {
                inputs.push(self.declaration_operand(value.dimension.clone(), true)?);
                json!({"dimension":inputs.len()-1})
            }
            LuaArgument::Scalar(value) => {
                let mut syntax = json!({"kind":value.kind,"value":value.value});
                if let Some(dtype) = &value.dtype {
                    inputs.push(self.declaration_operand(dtype.clone(), true)?);
                    syntax["dtype"] = json!({"input":inputs.len()-1});
                }
                if let Some(unit) = &value.duration_unit { syntax["duration_unit"] = json!(unit); }
                syntax
            }
            LuaArgument::Compound(CompoundArgument::Declaration { dtype, unused, unique, .. }) => {
                inputs.push(self.declaration_operand(dtype.clone(), true)?);
                json!({"kind":"declaration","dtype":{"input":inputs.len()-1},"unused":unused,"unique":unique})
            }
            LuaArgument::Compound(CompoundArgument::Table { entries }) => {
                let entries = entries.iter().map(|(key, value)| Ok((key.clone(), self.argument_recipe(value, inputs)?)))
                    .collect::<Result<serde_json::Map<_, _>>>()?;
                json!({"kind":"table","entries":entries})
            }
            LuaArgument::Compound(CompoundArgument::Fields { entries }) => {
                let entries = entries.iter().map(|entry| Ok(json!({"name":entry.name,"value":self.argument_recipe(&entry.value, inputs)?})))
                    .collect::<Result<Vec<_>>>()?;
                json!({"kind":"fields","entries":entries})
            }
        })
    }
}
