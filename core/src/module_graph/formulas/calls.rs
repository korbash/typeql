//! Symbolic calls are lowered once, with explicit method and receiver inputs.
use super::*;
use crate::lua_boundary::{CallConstruction, CompoundArgument, LuaArgument};
use crate::storage::CellInput;
use cell_operation::{Argument, Datum, Method};

impl Graph {
    pub(in crate::module_graph) fn call(&mut self, syntax: CallConstruction) -> Result<()> {
        if syntax.method.as_deref() == Some("guarantee") {
            return match self.guarantee(&syntax) {
                Err(error) if !error.invalidates_command() => {
                    self.constructor_error(&syntax.site, "guarantee", error.to_string())
                }
                result => result,
            };
        }
        let outcome = self
            .syntax_cell(syntax.callee.clone())
            .and_then(|receiver| self.call_recipe(&syntax, receiver))
            .and_then(|recipe| self.complete_expression(&syntax.site, "", recipe));
        match outcome {
            Ok(()) if syntax.method.as_deref() == Some("case") => self.trace_case(&syntax),
            Ok(()) if matches!(syntax.method.as_deref(), Some("filter" | "defined")) => {
                // These set constructors have no prepared fields, but their
                // saved declaration site still locates population failures.
                self.record_local_dimension(&syntax.site, syntax.site.location.clone())
            }
            Ok(()) => Ok(()),
            Err(error) if !error.invalidates_command() => {
                self.constructor_error(&syntax.site, "", error.to_string())
            }
            Err(error) => Err(error),
        }
    }

    fn call_recipe(&self, syntax: &CallConstruction, receiver: CellId) -> Result<CellFormula> {
        let Some(name) = syntax.method.as_deref() else {
            return crate::context::with(|c| {
                if matches!(
                    c.store.require_result(&receiver)?.value,
                    crate::semantic_plan::values::Value::Error(_)
                ) {
                    return c
                        .store
                        .formula(&receiver)?
                        .ok_or_else(|| "missing failed call operand".into());
                }
                Err("metric call has been removed; apply metrics through receiver.name".into())
            });
        };
        if name == "id" { return Err("id is a system metric, use .id instead of :id()".into()); }
        let method = Method::from_name(name)
            .ok_or_else(|| CoreError::Invalid(format!("no method {name} for receiver")))?;
        let arguments = syntax.arguments.iter().collect::<Vec<_>>();
        if method == Method::Defined {
            if !arguments.is_empty() {
                return Err("defined expects no arguments".into());
            }
            return Ok(CellFormula {
                operation: Operation::Defined,
                inputs: vec![CellInput::Cell(receiver)],
            });
        }
        if matches!(
            method.evaluator(),
            crate::operations::Evaluation::Construction
        ) {
            // `declare`, `require_storage`, `materialized_as`, `image`, ... are
            // declarations executed by Lua, never formula operations.
            return Err(CoreError::Invalid(format!(
                "{name} is a declaration, not a formula operation"
            )));
        }
        if method == Method::Case {
            return self.case_formula(receiver, &arguments, &syntax.site);
        }
        if method == Method::Literal {
            use crate::lua_boundary::{LuaDatum, ScalarSyntax};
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
                .filter(|_| !value.unit && matches!(value.value, LuaDatum::Null))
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
            if index == 0 && matches!(method, Method::At | Method::Asof | Method::Inverse) {
                inputs.push(self.scalar_argument(argument)?);
                values.push(Argument::Input(1));
            } else {
                let singleton = matches!(method, Method::Is | Method::IsNot);
                values.push(self.argument_recipe(argument, &mut inputs, singleton)?);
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
        singleton: bool,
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
            LuaArgument::Scalar(value) if value.requires_cell() => {
                inputs.push(self.literal_cell(value, singleton)?);
                Argument::Input(inputs.len() - 1)
            }
            LuaArgument::Scalar(value) => Argument::Scalar(value.datum()),
            LuaArgument::Compound(CompoundArgument::Table { entries }) => {
                let entries = entries
                    .iter()
                    .map(|(key, value)| {
                        Ok((key.clone(), self.argument_recipe(value, inputs, singleton)?))
                    })
                    .collect::<Result<BTreeMap<_, _>>>()?;
                Argument::Table(entries)
            }
            LuaArgument::Compound(CompoundArgument::Unsupported) => {
                return Err("expected a scalar or symbolic expression".into());
            }
        })
    }
}
