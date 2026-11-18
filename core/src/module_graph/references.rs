//! Transient syntax addresses and persistent facade references.
use super::*;
use crate::lua_boundary::{DimensionInput, SetOperator, SetSyntax};
use crate::storage::CellInput;
pub(crate) fn resolve(value: &Value) -> Result<Value> {
    crate::context::with(|c| {
        let mut graph = c.module_graph.borrow_mut();
        let result = graph.resolve(value)?;
        if let (Some(reference), Some(id)) = (value.as_str(), result.as_u64()) {
            graph.projections.insert(id, reference.into());
        }
        Ok(result)
    })
}
pub(crate) fn check_references(references: &[Value]) -> Result<()> {
    crate::context::with(|c| {
        let graph = c.module_graph.borrow();
        for reference in references.iter().filter_map(Value::as_str) {
            if let Some(id) = graph.values.get(reference).and_then(AddressValue::as_u64) {
                if let Some(message) = graph.error_message(id)? {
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
            DimensionInput::Address(address) => {
                if address.starts_with("@typeql:") {
                    let root = address.strip_suffix(":type").unwrap_or(&address);
                    if let Some(id) = self.values.get(root).and_then(AddressValue::as_u64) {
                        self.returned_reference(DimensionInput::Handle(id))
                    } else {
                        let value = self.values.get(&address).and_then(AddressValue::as_type)
                            .ok_or_else(|| CoreError::Invalid(format!("missing dimension address {address}")))?;
                        Ok(CellInput::Cell(self.type_cell(value)?))
                    }
                } else {
                    Ok(CellInput::Cell(self.type_cell(&address)?))
                }
            }
            DimensionInput::Handle(id) => {
                if let Some(operand) = self.expressions.get(&id) {
                    return Ok(CellInput::Cell(operand.cell.clone()));
                }
                if let Some(input) = crate::context::with(|c| c.store.memo_definition_reference(id))? {
                    return Ok(input);
                }
                self.cells.get(&id).cloned().map(CellInput::Cell).ok_or_else(||
                    CoreError::Invalid("reference has no logical declaration".into()))
            }
        }
    }

    pub(super) fn formula_operand(&self, input: DimensionInput) -> Result<CellId> {
        match input {
            DimensionInput::Address(key) if !key.starts_with("@typeql:") => type_cell_id(&key, &self.named_types),
            input => self.declaration_operand(input, false),
        }
    }

    pub(super) fn declaration_operand(&self, input: DimensionInput, type_slot: bool) -> Result<CellId> {
        match input {
            DimensionInput::Address(address) if address.starts_with("@typeql:") => {
                let value = self.address_value(&address)?;
                if let Some(key) = value.as_type() { return self.type_cell(key); }
                if type_slot { return Err("expected a type address".into()); }
                self.declaration_handle(value.as_u64().ok_or("expected a logical reference")?)
            }
            DimensionInput::Address(key) => self.type_cell(&key),
            DimensionInput::Handle(id) => self.declaration_handle(id),
            input => self.syntax_cell(input),
        }
    }
    fn declaration_handle(&self, id: u64) -> Result<CellId> {
        if let Some(operand) = self.expressions.get(&id) {
            return Ok(operand.cell.clone());
        }
        let spec = crate::context::with(|c| c.store.read_definition(id))?;
        if let Some(binding) = spec.get("name_reference").filter(|value| value.is_object()) {
            return self.name_input(binding);
        }
        self.cells.get(&id).cloned()
            .or_else(|| spec["cell"].as_str().map(|cell| CellId(cell.into())))
            .ok_or_else(|| CoreError::Internal("reference has no immutable cell".into()))
    }

    pub(super) fn syntax_cell(&self, reference: DimensionInput) -> Result<CellId> {
        match self.returned_reference(reference)? {
            CellInput::Name(key) => self.named_input(key),
            CellInput::Cell(cell) => Ok(cell),
        }
    }

    fn set_syntax(&self, syntax: SetSyntax) -> Result<CellId> {
        crate::context::with_sets(|sets| {
            for node in syntax.nodes {
                sets.insert(node)?;
            }
            Ok(())
        })?;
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
            let result = cell_evaluator()?.evaluate(&formula, fetch, crate::semantics::binary_type)?;
            if let StaticType::Set(dtype) = result.r#type {
                let key = crate::context::with_sets(|sets| dtype.restore(sets))?;
                return self.type_cell(&key);
            }
        }
        complete(formula)
    }

    /// References diagnose the immutable operation result, including transient views.
    fn error_message(&self, id: u64) -> Result<Option<String>> {
        let Some(cell) = self.cells.get(&id) else { return Ok(None); };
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
        let root = key.strip_suffix(":native").or_else(|| key.strip_suffix(":type")).unwrap_or(key);
        if let Some(id) = self.values.get(root).and_then(AddressValue::as_u64) {
            if let Some(message) = self.error_message(id)? {
                return Err(message.into());
            }
        }
        Err(format!("unresolved graph reference {key}").into())
    }

    /// Project an already declared type for an explicit native set read.
    /// Construction uses `syntax_cell`, which keeps symbolic Name inputs.
    pub(super) fn project_type(&self, input: DimensionInput) -> Result<String> {
        match input {
            DimensionInput::Address(key) if key.starts_with("@typeql:") => {
                Ok(self.address_value(&key)?.as_type().ok_or("expected a type address")?.into())
            }
            DimensionInput::Address(key) => Ok(key),
            DimensionInput::Set(syntax) => {
                let SetSyntax { operator, left, right, null, fields, nodes } = *syntax;
                crate::context::with_sets(|engine| {
                    for node in nodes { engine.insert(node)?; }
                    Ok(())
                })?;
                let left = self.project_type(left)?;
                let right = right.map(|input| self.project_type(input)).transpose()?;
                let fields = fields.into_iter().map(|field| {
                    Ok((field.name, self.project_type(field.dimension)?))
                }).collect::<Result<Vec<_>>>()?;
                let right = right.as_deref().unwrap_or("0");
                crate::context::with_sets(|engine| match operator {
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
                    crate::semantic_plan::values::StaticType::Set(dtype) => crate::context::with_sets(|engine| dtype.restore(engine)),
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

    pub(super) fn resolve(&self, value: &Value) -> Result<Value> {
        match value {
            Value::String(key) if key.starts_with("@typeql:") => {
                let value = self.address_value(key)?;
                if let Some(id) = value.as_u64() {
                    self.expose_operand_view(id, matches!(value, AddressValue::RawMetric(_)))?;
                }
                Ok(value.wire())
            }
            Value::Array(values) => values
                .iter()
                .map(|v| self.resolve(v))
                .collect::<Result<Vec<_>>>()
                .map(Value::Array),
            Value::Object(values) => {
                if values.contains_key("$typeql_name") || values.contains_key("$typeql_set") {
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
    pub(super) fn metric_view(&mut self, view: crate::lua_boundary::MetricViewDeclaration) -> Result<()> {
        let project = self.project.as_ref().map(|p| p.facade);
        let id = handle("legacy-metric-view", &view.native)?;
        definition(id, json!({"kind":"Metric","native_id":view.native,"project":project}))?;
        self.values.insert(view.reference, AddressValue::Handle(id));
        Ok(())
    }
}
