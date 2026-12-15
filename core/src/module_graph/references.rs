//! Transient syntax addresses and immutable cell references.
use super::*;
use crate::lua_boundary::{DimensionInput, SetBound};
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
            let formula = crate::context::with(|c| c.store.formula(&cell))?
                .ok_or("missing dimension formula")?;
            match formula.operation {
                Operation::NamedValue {
                    key: crate::storage::CellNameKey::Object { .. },
                    ..
                } => return Ok(false),
                Operation::NamedValue { .. } => {
                    let Some(CellInput::Cell(selected)) = formula.inputs.first() else {
                        return Ok(false);
                    };
                    cell = *selected;
                }
                Operation::Dimension { declaration } => {
                    return crate::context::with(|c| {
                        let key = crate::storage::CellNameKey::object(
                            declaration.namespace,
                            declaration.name,
                        );
                        Ok(c.store
                            .cell_get_name(&key)?
                            .is_some_and(|binding| !binding.metadata.is_exported()))
                    });
                }
                Operation::Set(_) => return Ok(false),
                Operation::PreparedFields(_) => return Ok(true),
                _ => {
                    use crate::semantic_plan::{
                        source,
                        values::{StaticType, Value},
                    };
                    return crate::context::with(|c| {
                        let result = c.store.require_result(&cell)?;
                        if matches!(result.value, Value::Error(_)) {
                            use crate::operations::Method;
                            return Ok(!qualified_write
                                && matches!(
                                    formula.operation,
                                    Operation::Image
                                        | Operation::Defined
                                        | Operation::OneOf
                                        | Operation::SetExpression { .. }
                                        | Operation::Call {
                                            method: Method::Filter | Method::Defined,
                                            ..
                                        }
                                ));
                        }
                        let StaticType::Set(_) = result.r#type else {
                            return Ok(false);
                        };
                        if !qualified_write {
                            return Ok(true);
                        }
                        let Value::Set {
                            source: Some(_),
                            ..
                        } = result.value
                        else {
                            return Ok(true);
                        };
                        let mut fetch = c.store.fetch();
                        let source = source::for_cell(&cell, &mut fetch)?;
                        // An explicit decoder view addresses implementation rows even when filtered.
                        Ok(!source.execution_local_identity())
                    });
                }
            }
        }
    }

    /// A metric key includes its domain and can move after a rebind. A
    /// closure or memo roots the actual declaration cell so that the normal
    /// replacement wave moves the result as well. Object aliases keep their
    /// public name and introduce no extra semantic cell.
    pub(crate) fn retained_reference(&self, reference: DimensionInput) -> Result<CellInput> {
        match self.returned_reference(reference.clone())? {
            CellInput::Name(crate::storage::CellNameKey::Metric { .. }) => {
                self.syntax_cell(reference).map(CellInput::Cell)
            }
            input => Ok(input),
        }
    }

    pub(crate) fn returned_reference(&self, reference: DimensionInput) -> Result<CellInput> {
        match reference {
            DimensionInput::Capture { key, published } => match published {
                Some(name) => Ok(CellInput::Name(name)),
                None => Self::captured_cell(&key).map(CellInput::Cell),
            },
            DimensionInput::Name { key } => Ok(CellInput::Name(key)),
            DimensionInput::Cell { cell } => Ok(CellInput::Cell(cell)),
            DimensionInput::Builtin { .. }
            | DimensionInput::Refinement(_)
            | DimensionInput::Literal { .. }
            | DimensionInput::Bound { .. } => Ok(CellInput::Cell(type_cell_for(
                &self.declared_type(reference)?,
                &mut complete,
            )?)),
            DimensionInput::Address(address) if address.starts_with("@typeql:") => {
                let value = self.read_address(&address)?;
                match value {
                    AddressValue::Published { key, .. } => Ok(CellInput::Name(key.clone())),
                    _ => Ok(CellInput::Cell(
                        value.cell().ok_or("expected a logical reference")?.clone(),
                    )),
                }
            }
            DimensionInput::Address(_) => Err("invalid graph reference".into()),
        }
    }

    fn captured_cell(key: &crate::storage::CellNameKey) -> Result<CellId> {
        crate::context::with(|c| {
            c.store.cell_get_name(key)?
                .map(|binding| binding.cell)
                .ok_or_else(|| "missing captured Lua declaration".into())
        })
    }

    pub(crate) fn syntax_cell(&self, reference: DimensionInput) -> Result<CellId> {
        if let DimensionInput::Capture { key, .. } = &reference {
            return Self::captured_cell(key);
        }
        if let DimensionInput::Address(address) = &reference {
            if address.starts_with("@typeql:") {
                return self
                    .read_address(address)?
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

    /// Diagnose the current immutable result.
    pub(super) fn error_message(&self, cell: &CellId) -> Result<Option<String>> {
        Ok(
            match crate::context::with(|c| c.store.require_result(cell))?.value {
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
        // A constructor can persist this message in an Error formula.
        Err("unresolved graph reference".into())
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
        let result = crate::context::with(|c| c.store.require_result(cell))?;
        match result.r#type {
            crate::semantic_plan::values::StaticType::Set(dtype) => Ok(dtype),
            _ => match result.value {
                crate::semantic_plan::values::Value::Error(error) => Err(error.into()),
                _ => Err("namespace type reference is not a dimension".into()),
            },
        }
    }
}
