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

    pub(super) fn method_name(
        &self,
        input: &DimensionInput,
    ) -> Result<Option<cell_operation::Method>> {
        if let DimensionInput::Address(address) = input {
            if address.starts_with("@typeql:") {
                if let AddressValue::Method { method, .. } = self.address_value(address)? {
                    return Ok(Some(*method));
                }
            }
        }
        Ok(None)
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

    fn set_syntax(&self, syntax: SetSyntax) -> Result<CellId> {
        let mut cells = vec![self.syntax_cell(syntax.left)?];
        if let Some(right) = syntax.right {
            cells.push(self.syntax_cell(right)?);
        }
        let mut names = Vec::with_capacity(syntax.fields.len());
        for field in syntax.fields {
            names.push(field.name);
            cells.push(self.syntax_cell(field.dimension)?);
        }
        let fetch = |cell: &CellId| {
            crate::context::with(|c| {
                Ok((
                    c.store.cell_formula(cell)?.ok_or("missing set operand")?,
                    c.store.cell_result_required(cell)?,
                ))
            })
        };
        let structural = cells
            .iter()
            .map(|cell| crate::context::with(|c| c.store.cell_formula(cell)))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .all(|formula| {
                formula.is_some_and(|formula| matches!(formula.operation, Operation::Set(_)))
            });
        let formula = CellFormula {
            operation: Operation::SetExpression {
                operator: syntax.operator,
                fields: names,
            },
            inputs: cells.into_iter().map(CellInput::Cell).collect(),
        };
        // Pure type syntax has the normalized structural identity. A set
        // expression that depends on a Name keeps the lookup as an input.
        if structural {
            use crate::semantic_plan::values::StaticType;
            let result = cell_evaluator()?.evaluate(&formula, fetch)?;
            if let StaticType::Set(dtype) = result.r#type {
                return type_cell_for(&dtype, &mut complete);
            }
        }
        complete(formula)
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
                carrier.datum_literal(
                    &literal
                        .value
                        .map(cell_operation::Datum::from)
                        .unwrap_or_default(),
                )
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
