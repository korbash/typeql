//! SDK combinators resolve their symbolic inputs in the same executor as calls.
use super::*;
use crate::lua_boundary::{
    DisplayScope, ExpressionSite, LuaArgument, ScalarSyntax, SdkConstruction, SdkOperator,
};
use crate::{module_graph::declaration_syntax, storage::CellInput};
use crate::semantic_plan::product::ProductOperand;

impl Graph {
    pub(in crate::module_graph) fn sdk(&mut self, syntax: SdkConstruction) -> Result<()> {
        let SdkConstruction {
            site,
            scope,
            operation,
        } = syntax;
        let name = operation.name();
        let family = matches!(operation, SdkOperator::Family { .. });
        match self.sdk_operation(&site, &scope, operation, name) {
            Err(error) if !error.invalidates_command() => {
                self.constructor_error(&site, name, error.to_string())?;
                if family {
                    // A bad declaration still owns both addresses. Reads on
                    // objects must report the original error, not a missing handle.
                    self.values.insert(
                        format!("{}:objects", site.reference),
                        self.values[&site.reference].clone(),
                    );
                }
                Ok(())
            }
            result => result,
        }
    }

    fn sdk_operation(
        &mut self,
        site: &ExpressionSite,
        _scope: &DisplayScope,
        operation: SdkOperator,
        name: &str,
    ) -> Result<()> {
        use SdkOperator::*;
        match operation {
            Family {
                options,
                argument_count,
            } => self.family(site, options, argument_count),
            HistoryFamily {
                namespace,
                object,
                options,
                argument_count,
            } => self.history_family(site, namespace, object, options, argument_count),
            HistoryBranch {
                family,
                label,
                argument_count,
            } => self.history_branch(site, family, label, argument_count),
            Known { receiver, argument_count } => self.known_keys(site, receiver, argument_count),
            Current {
                receiver,
                argument_count,
            } => self.history_current(site, receiver, argument_count),
            RequireStorage {
                target,
                target_scope,
                options,
            } => {
                let options = declaration_syntax::options(
                    &options,
                    "require_storage expects an optional options table",
                )?;
                declaration_syntax::option_names(options, &["from", "max_lag"], "require_storage")?;
                let tables = declaration_syntax::option(options, "from")
                    .map(declaration_syntax::storage_tables)
                    .transpose()?;
                let max_lag = declaration_syntax::max_lag(self, options)?;
                self.require_storage(site, target, &target_scope, tables, max_lag)
            }
            RowColumn {
                domain,
                column,
                dimension,
                optional,
            } => {
                let Some(dimension) = dimension else {
                    return Err(format!("row.{column}: колонка не объявлена в t:row").into());
                };
                let domain = self.syntax_cell(domain)?;
                let dtype = self.syntax_cell(
                    dimension
                        .dimension()
                        .cloned()
                        .ok_or("t:row: тип колонки должен быть типом TypeQL")?,
                )?;
                let cell = self.row_column(domain, dtype, &column, optional)?;
                let formula = crate::context::with(|c| c.store.formula(&cell))?
                    .ok_or_else(|| CoreError::Internal("row column without a formula".into()))?;
                self.complete_expression(site, name, formula)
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
                let message = "tq.one_of expects a non-empty array of dimensions";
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
            PositionalProduct { groups } => self.positional_product(site, &groups),
            Position { receiver, index } => {
                if index < 1 {
                    return Err("tuple position must be positive".into());
                }
                let receiver = self.syntax_cell(receiver)?;
                if let Some(component) = Self::key_position(receiver, index as usize)? {
                    self.values.insert(site.reference.clone(), AddressValue::Cell(component));
                    return Ok(());
                }
                self.complete_expression(site, name, CellFormula {
                    operation: Operation::Member(cell_operation::Member {
                        name: Some(index.to_string()),
                        projection: true,
                        ..Default::default()
                    }),
                    inputs: vec![CellInput::Cell(receiver)],
                })
            }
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
                if operator == SetOperator::Product {
                    return self.positional_product(site, &[vec![
                        ProductOperand::Value(left), ProductOperand::Value(right),
                    ]]);
                }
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
            TextParse { target, argument_count } => {
                let target = target
                    .dimension()
                    .filter(|_| argument_count == 1)
                    .ok_or("tq.String expects one parse target type")?;
                let target = self.declared_type(target.clone())?;
                let Some(parser) = self
                    .with_builtin_types(|types| Ok(crate::sets::TextParser::for_target(&target, types)))?
                else {
                    return Err(format!("tq.String has no text parser for {}", target.subject_name()?).into());
                };
                let dtype = parser.refinement();
                let cell = type_cell_for(&dtype, &mut complete)?;
                self.values.insert(site.reference.clone(), AddressValue::Cell(cell));
                Ok(())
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
            LocalDimension { arguments, parent, options } => {
                self.check_local_parent(site, arguments, parent, options)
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

    fn positional_product(
        &mut self,
        site: &ExpressionSite,
        groups: &[Vec<ProductOperand<LuaArgument>>],
    ) -> Result<()> {
        let formula = crate::semantic_plan::product::positional_formula(
            groups,
            |operand| self.set_operand(operand, crate::lua_boundary::SetOperator::Product),
            |cell| crate::context::with(|ctx| ctx.store.formula(cell)),
        )?;
        self.complete_expression(site, "product", formula)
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
        let result = crate::context::with(|c| c.store.require_result(&cell))?;
        match result.r#type {
            StaticType::Set(_) | StaticType::Error => Ok(cell),
            StaticType::Literal(dtype) => type_cell_for(&dtype, &mut complete),
            StaticType::Metric(_)
                if matches!(operator, SetOperator::PublicUnion | SetOperator::Intersection | SetOperator::Product) =>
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
