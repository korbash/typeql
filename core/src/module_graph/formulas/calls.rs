//! Symbolic calls are lowered once, with explicit method and receiver inputs.
use super::*;
use crate::lua_boundary::{CallConstruction, CompoundArgument, LuaArgument};
use crate::storage::CellInput;

impl Graph {
    pub(in crate::module_graph) fn call(&mut self, syntax: CallConstruction, foreign: bool) -> Result<()> {
        if foreign {
            return self.constructor_error(&syntax.site, "", "value belongs to another project".into());
        }
        let receiver = self.formula_operand(syntax.callee.clone())?;
        let method = self.method_name(&syntax.callee)?;
        let mut arguments = syntax.arguments.iter().collect::<Vec<_>>();
        if !syntax.receiver_argument_normalized && method.is_some() {
            if let Some(input) = arguments.first().and_then(|argument| argument.reference().or_else(|| argument.dimension())) {
                if self.syntax_cell(input.clone())? == receiver { arguments.remove(0); }
            }
        }
        let outcome = self.call_recipe(&syntax, receiver, method, &arguments);
        match outcome {
            Ok(recipe) => self.complete_expression(&syntax.site, "", recipe),
            Err(CoreError::Invalid(cause)) => self.constructor_error(&syntax.site, "", cause),
            Err(error) => Err(error),
        }
    }

    fn call_recipe(&self, syntax: &CallConstruction, receiver: CellId, method: Option<&str>, arguments: &[&LuaArgument]) -> Result<CellFormula> {
        if method == Some("case") { return self.case_formula(receiver, arguments); }
        if method == Some("literal") {
            use crate::lua_boundary::{ScalarKind, ScalarSyntax};
            let mut value = arguments.first().and_then(|argument| argument.scalar()).cloned().unwrap_or_else(ScalarSyntax::null);
            if let Some(dtype) = arguments.get(1).and_then(|argument| argument.dimension()) {
                value.dtype = Some(dtype.clone());
            }
            let literal = if let Some(dtype) = value.dtype.as_ref().filter(|_| value.kind == ScalarKind::Nil) {
                let dtype = self.nullable_type_input(self.syntax_cell(dtype.clone())?)?;
                complete(CellFormula {
                    operation: "literal".into(),
                    inputs: vec![CellInput::Cell(dtype)],
                    literals: Value::Null,
                })?
            } else {
                self.literal_cell(&value, value.dtype.is_none())?
            };
            return Ok(CellFormula {
                operation: "call".into(),
                inputs: vec![CellInput::Cell(receiver), CellInput::Cell(literal)],
                literals: json!({"method":"literal"}),
            });
        }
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


    /// Serializes literal syntax for a saved recipe and puts references in its input list.
    pub(super) fn argument_recipe(&self, argument: &LuaArgument, inputs: &mut Vec<CellId>) -> Result<Value> {
        Ok(match argument {
            LuaArgument::Reference(value) => {
                inputs.push(self.formula_operand(value.reference.clone())?);
                json!({"input":inputs.len()-1})
            }
            LuaArgument::Dimension(value) => {
                inputs.push(self.syntax_cell(value.dimension.clone())?);
                json!({"dimension":inputs.len()-1})
            }
            LuaArgument::Scalar(value) if value.dtype.is_some() || value.duration_unit.is_some() => {
                inputs.push(self.literal_cell(value, false)?);
                json!({"input":inputs.len()-1})
            }
            LuaArgument::Scalar(value) => json!({"kind":value.kind,"value":value.value}),
            LuaArgument::Compound(CompoundArgument::Declaration { dtype, unused, unique, .. }) => {
                inputs.push(self.syntax_cell(dtype.clone())?);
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
