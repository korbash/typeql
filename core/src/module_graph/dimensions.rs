//! Dimension definition cells and their current composition.
use super::*;

impl Graph {
    pub(super) fn dimension(&mut self, declaration: crate::lua_boundary::DimensionDeclaration, foreign: bool) -> Result<()> {
        let location = json!(declaration.location);
        let token = declaration.reference.clone();
        let name = declaration.name.clone();
        let namespace = declaration.namespace.clone();
        match self.install_dimension(declaration, foreign, &location) {
            Err(error) if !error.invalidates_command() => {
                let previous = if matches!(&error, CoreError::Semantic(error) if error.kind == crate::error::SemanticErrorKind::DuplicateDeclaration) {
                    crate::context::with(|c| c.store.cell_name(&namespace, &name))?
                } else { None };
                let related = previous.map(|previous| json!([previous.metadata["definition"],location])).unwrap_or(Value::Null);
                let cell = complete_at(CellFormula {operation: crate::storage::cell_operation::Operation::Error(error.to_string()), inputs: vec![]},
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

        let representation_type = self.syntax_cell(representation)?;
        let view_cell = view.map(|input| self.syntax_cell(input)).transpose()?;
        let parent_cell = parent.map(|input| self.syntax_cell(input)).transpose()?;
        let identity = has_identity.then(|| identity_name.unwrap_or_else(|| "__fact".into()));
        let representation = self.set_type_at(&representation_type)?;
        if let Some(view) = &view_cell { self.set_type_at(view)?; }
        if let Some(parent) = &parent_cell {
            let parent = self.set_type_at(parent)?;
            let same_representation = crate::context::with(|c| {
                use crate::read_model::editor_storage_kind;
                Ok::<_, CoreError>(editor_storage_kind(&c.store, &parent)? == editor_storage_kind(&c.store, &representation)?)
            })?;
            if identity.is_none() || !same_representation {
                return Err("child and parent must use the same identity representation".into());
            }
        }
        let cell = match view_cell {
            Some(cell) => cell,
            None => complete_at(CellFormula {
                operation: Operation::Dimension { declaration: crate::semantic_plan::identity::NominalDeclKey { namespace: namespace.clone(), name: name.clone() }, identity },
                inputs: std::iter::once(representation_type).chain(parent_cell).map(CellInput::Cell).collect(),
            },location,&Value::Null,None,&name)?,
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
        let composition = compose_current_names(&cell.0, std::iter::empty())?;
        crate::context::with(|c| c.store.cell_bind_composition(
            &cell.0,
            &CellName { source: None, cell: composition, metadata: json!({}) },
        ))
    }
}
