//! Dimension definition cells and their current composition.
use super::*;

impl Graph {
    pub(super) fn dimension(&mut self, declaration: crate::lua_boundary::DimensionDeclaration, foreign: bool) -> Result<()> {
        let location = json!(declaration.location);
        let token = declaration.reference.clone();
        let name = declaration.name.clone();
        let namespace = declaration.namespace.clone();
        match self.install_dimension(declaration, foreign, &location) {
            Err(CoreError::Invalid(cause)) => {
                let previous = if cause.starts_with("duplicate export ") {
                    crate::context::with(|c| c.store.cell_name(&namespace, &name))?
                } else { None };
                let related = previous.map(|previous| json!([previous.metadata["definition"],location])).unwrap_or(Value::Null);
                let cell = complete_at(CellFormula {operation:"error".into(),inputs:vec![],literals:json!(cause)},
                    &location,&related,None,&name)?;
                self.values.insert(token, AddressValue::Cell(cell));
                Ok(())
            }
            result => result,
        }
    }

    fn install_dimension(&mut self, declaration: crate::lua_boundary::DimensionDeclaration, foreign: bool, location: &Value) -> Result<()> {
        use crate::storage::CellInput;

        if foreign { return Err("value belongs to another project".into()); }
        let crate::lua_boundary::DimensionDeclaration {
            reference: token, name, namespace, representation, representation_project: _, parent, view,
            location: _, identity_name, has_identity, doc,
        } = declaration;
        crate::context::with(|c| c.store.cell_check_dimension_declaration(&namespace,&name,&json!(token)))?;

        let representation_key = self.project_type(representation.clone())?;
        let representation_type = self.syntax_cell(representation)?;
        let view_key = view.clone().map(|input| self.project_type(input)).transpose()?;
        let view_cell = view.map(|input| self.syntax_cell(input)).transpose()?;
        let parent_key = parent.clone().map(|input| self.project_type(input)).transpose()?;
        let parent_cell = parent.map(|input| self.syntax_cell(input)).transpose()?;
        let identity = has_identity.then(|| identity_name.unwrap_or_else(|| "__fact".into()));
        if let Some(parent) = &parent_key {
            if identity.is_none() || storage(parent)?["kind"] != storage(&representation_key)?["kind"] {
                return Err("child and parent must use the same identity representation".into());
            }
        }
        let cell = match view_cell {
            Some(cell) => cell,
            None => complete_at(CellFormula {
                operation: "dimension".into(),
                inputs: std::iter::once(representation_type).chain(parent_cell).map(CellInput::Cell).collect(),
                literals: json!({"namespace":namespace,"source":name,"identity":identity}),
            },location,&Value::Null,None,&name)?,
        };

        let key = if let Some(view) = &view_key {
            view.clone()
        } else {
            let value = crate::context::with(|c| c.store.cell_result_required(&cell))?;
            let crate::semantic_plan::values::StaticType::Set(dtype) = value.r#type else {
                return Err("dimension has no static type".into());
            };
            let kind = storage(&representation_key)?["kind"].as_str().unwrap_or("string").to_owned();
            crate::sets::TypeWire::present(&dtype, &name, &kind)?
        };

        let doc = json!(doc);
        crate::context::with(|c| c.store.cell_bind(
            &namespace, &name, &CellName {
                source:None,cell:cell.clone(),metadata:json!({
                    "kind":"dimension-declaration","declaration_ref":token,
                    "definition":location,"explicit_doc":doc,"doc":c.store.name_documentation(location,&doc)?,
                }),
            },
        ))?;
        self.values.insert(token, AddressValue::Cell(cell.clone()));
        self.named_types.insert(key,cell.clone());
        let composition = compose_current_names(&cell.0, std::iter::empty())?;
        crate::context::with(|c| c.store.cell_bind_composition(
            &cell.0,
            &CellName { source: None, cell: composition, metadata: json!({}) },
        ))
    }
}
