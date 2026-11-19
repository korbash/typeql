//! Transient syntax addresses and immutable cell references.
use super::*;
use crate::lua_boundary::{DimensionInput, SetOperator, SetSyntax};
use crate::storage::CellInput;
pub(crate) fn check_references(references: &[Value]) -> Result<()> {
    crate::context::with(|c| {
        let graph = c.module_graph.borrow();
        for reference in references.iter().filter_map(Value::as_str) {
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
            DimensionInput::Address(address) if address.starts_with("@typeql:") => {
                let value = self.address_value(&address)?;
                match value {
                    AddressValue::Published { key, .. } => Ok(CellInput::Name(key.clone())),
                    _ => Ok(CellInput::Cell(value.cell().ok_or("expected a logical reference")?.clone())),
                }
            }
            DimensionInput::Address(address) => Ok(CellInput::Cell(self.type_cell(&address)?)),
        }
    }

    pub(super) fn method_name(&self, input: &DimensionInput) -> Result<Option<&str>> {
        if let DimensionInput::Address(address) = input {
            if address.starts_with("@typeql:") {
                if let AddressValue::Method { name, .. } = self.address_value(address)? {
                    return Ok(Some(name));
                }
            }
        }
        Ok(None)
    }

    pub(super) fn formula_operand(&self, input: DimensionInput) -> Result<CellId> {
        match input {
            DimensionInput::Address(key) if !key.starts_with("@typeql:") => type_cell_id(&key, &self.named_types),
            input => self.syntax_cell(input),
        }
    }

    pub(super) fn syntax_cell(&self, reference: DimensionInput) -> Result<CellId> {
        if let DimensionInput::Address(address) = &reference {
            if address.starts_with("@typeql:") {
                return self.address_value(address)?.cell().cloned().ok_or_else(|| "expected a logical reference".into());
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
        let fetch = |cell: &CellId| crate::context::with(|c| {
            Ok((c.store.cell_formula(cell)?.ok_or("missing set operand")?, c.store.cell_result_required(cell)?))
        });
        let structural = cells.iter().map(|cell| crate::context::with(|c| c.store.cell_formula(cell)))
            .collect::<Result<Vec<_>>>()?.into_iter()
            .all(|formula| formula.is_some_and(|formula| formula.operation == "set"));
        let formula = CellFormula {
            operation: "set-expression".into(),
            inputs: cells.into_iter().map(CellInput::Cell).collect(),
            literals: json!({"operator":syntax.operator,"fields":names}),
        };
        // Pure types have the same structural identity whether Lua passed a
        // cached type key or the syntax for constructing that type.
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
        Ok(match crate::context::with(|c| c.store.cell_result_required(cell))?.value {
            crate::semantic_plan::values::Value::Error(cause) => Some(cause),
            _ => None,
        })
    }
    pub(crate) fn type_cell(&self, key: &str) -> Result<CellId> {
        type_cell(key, &self.named_types)
    }
    pub(super) fn address_value(&self, key: &str) -> Result<&AddressValue> {
        if let Some(value) = self.values.get(key) {
            return Ok(value);
        }
        let root = key.strip_suffix(":type").unwrap_or(key);
        if let Some(value) = self.values.get(root) { return Ok(value); }
        Err(format!("unresolved graph reference {key}").into())
    }

    /// Project an already declared type for an explicit native set read.
    /// Construction uses `syntax_cell`, which keeps symbolic Name inputs.
    pub(super) fn project_type(&self, input: DimensionInput) -> Result<String> {
        match input {
            DimensionInput::Address(key) if !key.starts_with("@typeql:") => Ok(key),
            DimensionInput::Set(syntax) => {
                let SetSyntax { operator, left, right, null, fields } = *syntax;
                let left = self.project_type(left)?;
                let right = right.map(|input| self.project_type(input)).transpose()?;
                let fields = fields.into_iter().map(|field| {
                    Ok((field.name, self.project_type(field.dimension)?))
                }).collect::<Result<Vec<_>>>()?;
                let right = right.as_deref().unwrap_or("0");
                crate::sets::with_wire(|engine| match operator {
                    SetOperator::Negate => engine.negate(&left),
                    SetOperator::Union => engine.combine("union", &left, right),
                    SetOperator::Intersection => engine.combine("intersection", &left, right),
                    SetOperator::PublicUnion => crate::set_ops::public_union(engine, &left, right, null.as_deref().unwrap_or("")),
                    SetOperator::Product => crate::set_ops::product(engine, &left, right),
                    SetOperator::NamedProduct => crate::semantics::named_product(engine, &left, &fields),
                })
            }
            input => {
                let cell = match self.returned_reference(input)? {
                    CellInput::Cell(cell) => cell,
                    CellInput::Name(key) => crate::context::with(|c| c.store.cell_name(&key.namespace, &key.storage_name()))?
                        .ok_or_else(|| CoreError::Invalid(format!("no namespace export {}.{}", key.namespace, key.name)))?.cell,
                };
                match crate::context::with(|c| c.store.cell_result_required(&cell))?.r#type {
                    crate::semantic_plan::values::StaticType::Set(dtype) => {
                        let kind = crate::context::with(|c| crate::read_model::editor_storage_kind(&c.store, &dtype))?;
                        crate::sets::TypeWire::present(&dtype, "", &kind)
                    }
                    _ => Err("namespace type reference is not a dimension".into()),
                }
            }
        }
    }

    pub(crate) fn projected_identity(&self, input: DimensionInput) -> Result<CellId> {
        match input {
            DimensionInput::Address(key) if !key.starts_with("@typeql:") => type_cell_id(&key, &self.named_types),
            input @ DimensionInput::Set(_) => type_cell_id(&self.project_type(input)?, &self.named_types),
            input => match self.returned_reference(input)? {
                CellInput::Cell(cell) => Ok(cell),
                CellInput::Name(key) => crate::context::with(|c| c.store.cell_name(&key.namespace, &key.storage_name()))?
                    .map(|binding| binding.cell)
                    .ok_or_else(|| CoreError::Invalid(format!("no namespace export {}.{}", key.namespace, key.name))),
            },
        }
    }

    pub(crate) fn resolve(&self, value: &Value) -> Result<Value> {
        match value {
            Value::String(key) if key.starts_with("@typeql:") => {
                if key.ends_with(":type") {
                    return self.project_type(DimensionInput::Address(key.clone())).map(Value::String);
                }
                Ok(self.address_value(key)?.wire())
            }
            Value::Array(values) => values
                .iter()
                .map(|v| self.resolve(v))
                .collect::<Result<Vec<_>>>()
                .map(Value::Array),
            Value::Object(values) => {
                if values.contains_key("$typeql_name") || values.contains_key("$typeql_set") || values.contains_key("$typeql_cell") {
                    let input = serde_json::from_value(value.clone())
                        .map_err(|error| CoreError::Invalid(error.to_string()))?;
                    return self.project_type(input).map(Value::String);
                }
                let mut out = serde_json::Map::new();
                for (key, value) in values {
                    let key = if key.starts_with("@typeql:") {
                        self.resolve(&json!(key))?.to_string()
                    } else {
                        key.clone()
                    };
                    out.insert(key, self.resolve(value)?);
                }
                Ok(Value::Object(out))
            }
            _ => Ok(value.clone()),
        }
    }
}
