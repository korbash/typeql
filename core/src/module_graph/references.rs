//! Transient syntax addresses and immutable cell references.
use super::*;
use crate::lua_boundary::{DimensionInput, SetBound, SetSyntax};
use crate::storage::CellInput;
pub(crate) fn check_references(references: &[String]) -> Result<()> {
    crate::context::with(|c| {
        let graph = c.module_graph.borrow();
        for reference in references {
            if let Some(cell) = graph.values.get(reference).and_then(AddressValue::cell) {
                if let Some(message) = graph.error_message(cell)? {
                    return Err(message.into());
                }
            }
        }
        Ok(())
    })
}
impl Graph {
    pub(super) fn local_dimension(&self, mut cell: CellId, qualified_write: bool) -> Result<bool> {
        loop {
            let formula = crate::context::with(|c| c.store.cell_formula(&cell))?
                .ok_or("missing dimension formula")?;
            match formula.operation {
                Operation::NamedValue { key: crate::storage::CellNameKey::Object { .. }, .. } => return Ok(false),
                Operation::NamedValue { .. } => {
                    let Some(CellInput::Cell(selected)) = formula.inputs.first() else {
                        return Ok(false);
                    };
                    cell = *selected;
                }
                Operation::Dimension { declaration } => {
                    return crate::context::with(|c| {
                        let key = crate::storage::CellNameKey::object(declaration.namespace, declaration.name);
                        Ok(c.store.cell_get_name(&key)?.is_some_and(|binding| !binding.metadata.is_exported()))
                    });
                }
                Operation::Set(_) => return Ok(false),
                Operation::PreparedFields(_) => return Ok(true),
                _ => {
                    use crate::semantic_plan::values::{resolve_source, StaticType, Value};
                    return crate::context::with(|c| {
                        let result = c.store.cell_result_required(&cell)?;
                        let StaticType::Set(_) = result.r#type else { return Ok(false) };
                        if !qualified_write {
                            return Ok(true);
                        }
                        let Value::Set { source: Some(source), .. } = result.value else {
                            return Ok(true);
                        };
                        let source = resolve_source(&source, &formula, |input| {
                            Ok((
                                c.store.cell_formula(input)?.ok_or("missing receiver source formula")?,
                                c.store.cell_result_required(input)?,
                            ))
                        })?;
                        // An explicit decoder view addresses implementation rows even when filtered.
                        Ok(!source.execution_local_identity())
                    });
                }
            }
        }
    }

    pub(crate) fn returned_reference(&self, reference: DimensionInput) -> Result<CellInput> {
        match reference {
            DimensionInput::Name { key } => Ok(CellInput::Name(key)),
            DimensionInput::Cell { cell } => Ok(CellInput::Cell(cell)),
            DimensionInput::Set(syntax) => Ok(CellInput::Cell(self.set_syntax(*syntax)?)),
            DimensionInput::Builtin { .. }
            | DimensionInput::Refinement(_)
            | DimensionInput::Literal { .. }
            | DimensionInput::Bound { .. } => Ok(CellInput::Cell(type_cell_for(
                &self.declared_type(reference)?,
                &mut complete,
            )?)),
            DimensionInput::Address(address) if address.starts_with("@typeql:") => {
                let value = self.address_value(&address)?;
                match value {
                    AddressValue::Published { key, .. } => Ok(CellInput::Name(key.clone())),
                    _ => Ok(CellInput::Cell(
                        value.cell().ok_or("expected a logical reference")?.clone(),
                    )),
                }
            }
            DimensionInput::Address(address) => {
                Err(format!("invalid graph reference {address}").into())
            }
        }
    }

    pub(crate) fn syntax_cell(&self, reference: DimensionInput) -> Result<CellId> {
        if let DimensionInput::Address(address) = &reference {
            if address.starts_with("@typeql:") {
                return self
                    .address_value(address)?
                    .cell()
                    .cloned()
                    .ok_or_else(|| "expected a logical reference".into());
            }
        }
        match self.returned_reference(reference)? {
            CellInput::Name(key) => self.named_input(key),
            CellInput::Cell(cell) => Ok(cell),
        }
    }

    fn set_syntax(&self, mut syntax: SetSyntax) -> Result<CellId> {
        let mut cells = Vec::new();
        if syntax.operator == crate::lua_boundary::SetOperator::NamedProduct {
            if syntax.left.is_some() || syntax.right.is_some() {
                return Err("named product accepts only its fields".into());
            }
        } else {
            cells
                .push(self.syntax_cell(syntax.left.ok_or("set expression needs a left operand")?)?);
            if let Some(right) = syntax.right {
                cells.push(self.syntax_cell(right)?);
            }
        }
        syntax
            .fields
            .sort_by(|left, right| left.name.cmp(&right.name));
        let mut names = Vec::with_capacity(syntax.fields.len());
        for field in syntax.fields {
            names.push(field.name);
            let dimension = field.dimension.ok_or("product fields must be dimensions")?;
            cells.push(self.syntax_cell(dimension)?);
        }
        // Normalize the result type without erasing the expression that created it.
        complete(CellFormula {
            operation: Operation::SetExpression {
                operator: syntax.operator,
                fields: names,
            },
            inputs: cells.into_iter().map(CellInput::Cell).collect(),
        })
    }

    /// Diagnose the current immutable result.
    pub(super) fn error_message(&self, cell: &CellId) -> Result<Option<String>> {
        Ok(
            match crate::context::with(|c| c.store.cell_result_required(cell))?.value {
                crate::semantic_plan::values::Value::Error(cause) => Some(cause.into_message()),
                _ => None,
            },
        )
    }
    pub(super) fn address_value(&self, key: &str) -> Result<&AddressValue> {
        if let Some(value) = self.values.get(key) {
            return Ok(value);
        }
        let root = key.strip_suffix(":type").unwrap_or(key);
        if let Some(value) = self.values.get(root) {
            return Ok(value);
        }
        Err(format!("unresolved graph reference {key}").into())
    }

    pub(super) fn declared_type(
        &self,
        input: DimensionInput,
    ) -> Result<crate::semantic_plan::Type> {
        use crate::semantic_plan::Type;
        match input {
            DimensionInput::Builtin { builtin } => Ok(Type::builtin(builtin)),
            DimensionInput::Bound {
                bound: SetBound::Empty,
            } => Ok(Type::empty()),
            DimensionInput::Bound {
                bound: SetBound::Any,
            } => Ok(Type::any()),
            DimensionInput::Refinement(syntax) => {
                let predicate = crate::sets::Predicate::from_syntax(
                    syntax.predicate.as_deref(),
                    syntax.temporal.as_deref(),
                    syntax.unit.as_deref(),
                    syntax.step,
                )?;
                Ok(Type::refined(self.declared_type(syntax.parent)?, predicate))
            }
            DimensionInput::Literal { literal } => {
                let carrier =
                    self.declared_type(literal.dtype.clone().ok_or("literal has no carrier")?)?;
                carrier.literal(&literal.datum())
            }
            input => self.set_type_at(&self.syntax_cell(input)?),
        }
    }

    pub(super) fn set_type_at(&self, cell: &CellId) -> Result<crate::semantic_plan::Type> {
        let result = crate::context::with(|c| c.store.cell_result_required(cell))?;
        match result.r#type {
            crate::semantic_plan::values::StaticType::Set(dtype) => Ok(dtype),
            _ => match result.value {
                crate::semantic_plan::values::Value::Error(error) => Err(error.into()),
                _ => Err("namespace type reference is not a dimension".into()),
            },
        }
    }
}
