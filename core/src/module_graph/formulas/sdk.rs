//! SDK combinators resolve their symbolic inputs in the same executor as calls.
use super::*;
use crate::lua_boundary::{
    DisplayScope, ExpressionSite, LuaArgument, ScalarSyntax, SdkConstruction, SdkOperator,
};
use crate::{module_graph::declaration_syntax, storage::CellInput};

impl Graph {
    pub(in crate::module_graph) fn sdk(&mut self, syntax: SdkConstruction) -> Result<()> {
        let SdkConstruction {
            site,
            scope,
            operation,
        } = syntax;
        let name = operation.name();
        match self.sdk_operation(&site, &scope, operation, name) {
            Err(error) if !error.invalidates_command() => {
                self.constructor_error(&site, name, error.to_string())
            }
            result => result,
        }
    }

    fn sdk_operation(
        &mut self,
        site: &ExpressionSite,
        scope: &DisplayScope,
        operation: SdkOperator,
        name: &str,
    ) -> Result<()> {
        use SdkOperator::*;
        match operation {
            BindingSource { domain, storage } => self.binding_source(
                site,
                domain,
                declaration_syntax::table_binding(&storage)?,
                scope,
            ),
            BindingCatalog { options } => {
                let (domain, rows, label) = declaration_syntax::catalog(&options)?;
                self.binding_catalog(site, domain, rows, label, scope)
            }
            BindingRead { source } => self.binding_read(site, source),
            BindingFrom {
                target,
                target_scope,
                decoded,
                decoded_scope,
                sources,
                callable,
                options,
            } => {
                if !callable {
                    return Err("from requires an explicit builder function".into());
                }
                let message = "from requires an explicit inverse identity metric";
                let options = declaration_syntax::options(&options, message)?;
                declaration_syntax::option_names(options, &["identity"], "from")?;
                let identity = declaration_syntax::option(options, "identity")
                    .and_then(crate::lua_boundary::LuaArgument::string)
                    .filter(|name| !name.is_empty())
                    .ok_or(message)?;
                self.binding_from(
                    site,
                    target,
                    &target_scope,
                    decoded,
                    &decoded_scope,
                    sources,
                    identity.to_owned(),
                )
            }
            Literal { value } => self.sdk_literal(
                site,
                name,
                value
                    .scalar()
                    .ok_or("expected a scalar expression")?
                    .clone(),
            ),
            Value { dimension, value } => {
                let dtype = dimension.dimension().ok_or("value expects a dimension")?;
                let mut value = value
                    .scalar()
                    .ok_or("expected a scalar expression")?
                    .clone();
                value.dtype = Some(dtype.clone());
                self.sdk_literal(site, name, value)
            }
            Duration { unit, value } => {
                let mut value = value
                    .scalar()
                    .filter(|scalar| !scalar.requires_cell())
                    .ok_or("duration count must be a finite integer")?
                    .clone();
                value.duration_unit = Some(unit);
                self.sdk_literal(site, name, value)
            }
            OneOf { alternatives } => {
                let message = "tq.one_of expects an array of at least two dimensions";
                let alternatives = declaration_syntax::options(&alternatives, message)?;
                let alternatives = declaration_syntax::dense_list(alternatives, message)?
                    .into_iter()
                    .map(|argument| {
                        argument
                            .reference()
                            .or_else(|| argument.dimension())
                            .cloned()
                            .ok_or_else(|| {
                                CoreError::Invalid(
                                    "one_of expects dimensions or metrics as Defined(f)".into(),
                                )
                            })
                    })
                    .collect::<Result<Vec<_>>>()?;
                self.logical_union(site, name, alternatives)
            }
            Tuple { values } => self.sdk_tuple(site, name, values),
            Image {
                value,
                names,
                argument_count,
            } => self.image(site, value, names, argument_count),
            SetOperation {
                operator,
                left,
                right,
            } => {
                use crate::lua_boundary::SetOperator;
                if operator == SetOperator::NamedProduct {
                    return Err("named product expects a table".into());
                }
                let mut inputs = vec![CellInput::Cell(self.set_operand(&left, operator)?)];
                if operator != SetOperator::Negate {
                    inputs.push(CellInput::Cell(self.set_operand(&right, operator)?));
                }
                self.complete_expression(
                    site,
                    name,
                    CellFormula {
                        operation: Operation::SetExpression {
                            operator,
                            fields: Vec::new(),
                        },
                        inputs,
                    },
                )
            }
            Length { symbol_kind } => Err(format!(
                "cannot take the Lua length of a symbolic {}",
                symbol_kind.name()
            )
            .into()),
            UnsupportedOperator { operator } => {
                Err(format!("Lua operator {operator} is not supported for symbolic values").into())
            }
            UnpublishedDimension => {
                Err("local dimension must be exported before its references can be resolved".into())
            }
            NamedProduct { fields } => self.named_product(site, &fields),
            WithFieldsIn { namespace, fields } => self.field_destination(site, namespace, fields),
            UnknownApi { member } => Err(format!("tq.{member} is not part of the API").into()),
            Invalid { message } => Err(message.into()),
            Witness { value } => {
                let input = value
                    .reference()
                    .or_else(|| value.dimension())
                    .ok_or("witness expects a dimension, metric or scalar fact")?;
                self.complete_expression(
                    site,
                    name,
                    CellFormula {
                        operation: Operation::Witness,
                        inputs: vec![CellInput::Cell(self.syntax_cell(input.clone())?)],
                    },
                )
            }
        }
    }

    fn set_operand(
        &self,
        argument: &LuaArgument,
        operator: crate::lua_boundary::SetOperator,
    ) -> Result<CellId> {
        use crate::lua_boundary::SetOperator;
        use crate::semantic_plan::values::StaticType;

        if operator == SetOperator::PublicUnion && argument.is_null() {
            return type_cell_for(&self.builtin_type("Null")?, &mut complete);
        }
        let cell = if let Some(reference) = argument.dimension().or_else(|| argument.reference()) {
            self.syntax_cell(reference.clone())?
        } else if let Some(scalar) = argument
            .scalar()
            .filter(|value| value.unit || value.dtype.is_some())
        {
            self.literal_cell(scalar, true)?
        } else {
            return Err("set operation requires dimensions".into());
        };
        let result = crate::context::with(|c| c.store.cell_result_required(&cell))?;
        match result.r#type {
            StaticType::Set(_) | StaticType::Error => Ok(cell),
            StaticType::Literal(dtype) => type_cell_for(&dtype, &mut complete),
            StaticType::Metric(_)
                if matches!(operator, SetOperator::Intersection | SetOperator::Product) =>
            {
                complete(CellFormula {
                    operation: Operation::Defined,
                    inputs: vec![CellInput::Cell(cell)],
                })
            }
            _ => Err("set operation requires dimensions".into()),
        }
    }

    fn sdk_tuple(
        &mut self,
        site: &ExpressionSite,
        name: &str,
        values: Vec<LuaArgument>,
    ) -> Result<()> {
        let fields = match values.as_slice() {
            [value] => value.entries(),
            _ => None,
        };
        let named = fields.is_some();
        let mut inputs = Vec::new();
        let mut components = Vec::new();
        if let Some(fields) = fields {
            if !fields.is_empty()
                && fields
                    .keys()
                    .all(|key| matches!(key, cell_operation::TableKey::Index(_)))
            {
                return Err("use tq.tuple(x, y) for a positional tuple".into());
            }
            for (key, value) in fields {
                let name = declaration_syntax::record_field(key, "tuple")?;
                components.push(cell_operation::Component {
                    name: Some(name.to_owned()),
                    value: self.argument_recipe(value, &mut inputs, false)?,
                });
            }
        } else {
            for value in &values {
                components.push(cell_operation::Component {
                    name: None,
                    value: self.argument_recipe(value, &mut inputs, false)?,
                });
            }
        }
        self.complete_expression(
            site,
            name,
            CellFormula {
                operation: Operation::Product {
                    named,
                    fields: components,
                },
                inputs: inputs.into_iter().map(CellInput::Cell).collect(),
            },
        )
    }

    fn sdk_literal(
        &mut self,
        site: &ExpressionSite,
        name: &str,
        value: ScalarSyntax,
    ) -> Result<()> {
        let literal = self.literal_cell(&value, false)?;
        self.complete_expression(
            site,
            name,
            CellFormula {
                operation: Operation::LiftLiteral,
                inputs: vec![
                    CellInput::Cell(type_cell_for(
                        &crate::semantic_plan::Type::any(),
                        &mut complete,
                    )?),
                    CellInput::Cell(literal),
                ],
            },
        )
    }
}
