//! Symbolic calls are lowered once, with explicit method and receiver inputs.
use super::*;
use crate::lua_boundary::{BuiltinCall, CallConstruction, CompoundArgument, LuaArgument};
use crate::storage::CellInput;
use cell_operation::{Argument, Datum, Method, Scalar};

impl Graph {
    pub(in crate::module_graph) fn call(&mut self, syntax: CallConstruction) -> Result<()> {
        let receiver = self.syntax_cell(syntax.callee.clone())?;
        let method = self.method_name(&syntax.callee)?;
        let mut arguments = syntax.arguments.iter().collect::<Vec<_>>();
        if !syntax.receiver_argument_normalized && method.is_some() {
            if let Some(input) = arguments
                .first()
                .and_then(|argument| argument.reference().or_else(|| argument.dimension()))
            {
                if self.syntax_cell(input.clone())? == receiver {
                    arguments.remove(0);
                }
            }
        }
        let outcome = self.call_recipe(&syntax, receiver, method, &arguments);
        match outcome {
            Ok(recipe) => self.complete_expression(&syntax.site, "", recipe),
            Err(error) if !error.invalidates_command() => {
                self.constructor_error(&syntax.site, "", error.to_string())
            }
            Err(error) => Err(error),
        }
    }

    fn call_recipe(
        &self,
        syntax: &CallConstruction,
        receiver: CellId,
        method: Option<Method>,
        arguments: &[&LuaArgument],
    ) -> Result<CellFormula> {
        let method = match (&syntax.builtin, method) {
            (Some(BuiltinCall::Filter), _) => Method::Filter,
            (None, Some(method)) => method,
            (None, None) => {
                return crate::context::with(|context| {
                    if matches!(
                        context.store.cell_result_required(&receiver)?.value,
                        crate::semantic_plan::values::Value::Error(_)
                    ) {
                        return context
                            .store
                            .cell_formula(&receiver)?
                            .ok_or_else(|| "missing failed call operand".into());
                    }
                    Err("metric call has been removed; apply metrics through receiver.name".into())
                });
            }
        };
        if method == Method::Case {
            return self.case_formula(receiver, arguments);
        }
        if method == Method::Literal {
            use crate::{lua_boundary::ScalarSyntax, semantic_plan::LiteralKind};
            let mut value = arguments
                .first()
                .and_then(|argument| argument.scalar())
                .cloned()
                .unwrap_or_else(ScalarSyntax::null);
            if let Some(dtype) = arguments.get(1).and_then(|argument| argument.dimension()) {
                value.dtype = Some(dtype.clone());
            }
            let literal = if let Some(dtype) = value
                .dtype
                .as_ref()
                .filter(|_| value.kind == LiteralKind::Null)
            {
                let dtype = self.nullable_type_input(self.syntax_cell(dtype.clone())?)?;
                complete(CellFormula {
                    operation: Operation::Literal(Datum::Null),
                    inputs: vec![CellInput::Cell(dtype)],
                })?
            } else {
                self.literal_cell(&value, value.dtype.is_none())?
            };
            return Ok(CellFormula {
                operation: Operation::Call {
                    method: Method::Literal,
                    arguments: vec![],
                },
                inputs: vec![CellInput::Cell(receiver), CellInput::Cell(literal)],
            });
        }
        let mut inputs = vec![receiver];
        let mut values = Vec::new();
        for (index, argument) in arguments.iter().enumerate() {
            if index == 0 && matches!(method, Method::Asof | Method::Inverse) {
                inputs.push(self.scalar_argument(argument)?);
                values.push(Argument::Input(1));
            } else {
                values.push(self.argument_recipe(argument, &mut inputs)?);
            }
        }
        Ok(CellFormula {
            operation: Operation::Call {
                method,
                arguments: values,
            },
            inputs: inputs.into_iter().map(CellInput::Cell).collect(),
        })
    }

    /// Resolve child addresses in the stable order of the argument packet.
    pub(super) fn argument_recipe(
        &self,
        argument: &LuaArgument,
        inputs: &mut Vec<CellId>,
    ) -> Result<Argument> {
        Ok(match argument {
            LuaArgument::Reference(value) => {
                inputs.push(self.syntax_cell(value.reference.clone())?);
                Argument::Input(inputs.len() - 1)
            }
            LuaArgument::Dimension(value) => {
                inputs.push(self.syntax_cell(value.dimension.clone())?);
                Argument::Dimension(inputs.len() - 1)
            }
            LuaArgument::Scalar(value)
                if value.dtype.is_some() || value.duration_unit.is_some() =>
            {
                inputs.push(self.literal_cell(value, false)?);
                Argument::Input(inputs.len() - 1)
            }
            LuaArgument::Scalar(value) => Argument::Scalar(Scalar::from(value)),
            LuaArgument::Compound(CompoundArgument::Table { entries }) => {
                let entries = entries
                    .iter()
                    .map(|(key, value)| Ok((key.clone(), self.argument_recipe(value, inputs)?)))
                    .collect::<Result<BTreeMap<_, _>>>()?;
                Argument::Table(entries)
            }
        })
    }
}
