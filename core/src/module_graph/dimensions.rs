//! Dimension definition cells and their current composition.
use super::*;

impl Graph {
    pub(super) fn dimension(
        &mut self,
        declaration: crate::lua_boundary::DimensionDeclaration,
    ) -> Result<()> {
        let location = declaration.location.clone();
        let token = declaration.reference.clone();
        let name = declaration.name.clone();
        let namespace = declaration.namespace.clone();
        match self.install_dimension(declaration, &location) {
            Err(error) if !error.invalidates_command() => {
                let previous = if matches!(&error, CoreError::Semantic(error) if error.kind == crate::error::SemanticErrorKind::DuplicateDeclaration)
                {
                    crate::context::with(|c| {
                        c.store
                            .cell_get_name(&crate::storage::CellNameKey::object(&namespace, &name))
                    })?
                } else {
                    None
                };
                let related = previous
                    .into_iter()
                    .flat_map(|previous| previous.metadata.related(None))
                    .chain([location.clone().into()])
                    .collect();
                let cell = complete_at(
                    CellFormula {
                        operation: crate::storage::cell_operation::Operation::Error(
                            error.to_string(),
                        ),
                        inputs: vec![],
                    },
                    &location,
                    related,
                    &name,
                )?;
                self.values.insert(token, AddressValue::Cell(cell));
                Ok(())
            }
            result => result,
        }
    }

    fn install_dimension(
        &mut self,
        declaration: crate::lua_boundary::DimensionDeclaration,
        location: &DeclarationLocation,
    ) -> Result<()> {
        use crate::storage::CellInput;

        let crate::lua_boundary::DimensionDeclaration {
            reference: token,
            name,
            namespace,
            representation,
            parent,
            view,
            location: _,
            identity_name,
            has_identity,
            doc,
        } = declaration;
        crate::context::with(|c| {
            c.store
                .cell_check_dimension_declaration(&namespace, &name, &token)
        })?;

        let representation_type = self.syntax_cell(representation)?;
        let view_cell = view.map(|input| self.syntax_cell(input)).transpose()?;
        let parent_cell = parent.map(|input| self.syntax_cell(input)).transpose()?;
        let identity = has_identity.then(|| identity_name.unwrap_or_else(|| "__fact".into()));
        let representation = self.set_type_at(&representation_type)?;
        if let Some(view) = &view_cell {
            self.set_type_at(view)?;
        }
        if let Some(parent) = &parent_cell {
            let parent = self.set_type_at(parent)?;
            let same_representation = crate::context::with(|c| {
                use crate::read_model::editor_storage_kind;
                Ok::<_, CoreError>(
                    editor_storage_kind(&c.store, &parent)?
                        == editor_storage_kind(&c.store, &representation)?,
                )
            })?;
            if identity.is_none() || !same_representation {
                return Err("child and parent must use the same identity representation".into());
            }
        }
        let cell = match view_cell {
            Some(cell) => cell,
            None => complete_at(
                CellFormula {
                    operation: Operation::Dimension {
                        declaration: crate::semantic_plan::identity::NominalDeclKey {
                            namespace: namespace.clone(),
                            name: name.clone(),
                        },
                        identity,
                    },
                    inputs: std::iter::once(representation_type)
                        .chain(parent_cell)
                        .map(CellInput::Cell)
                        .collect(),
                },
                location,
                Vec::new(),
                &name,
            )?,
        };

        crate::context::with(|c| {
            c.store.cell_put_name(
                &crate::storage::CellNameKey::object(&namespace, &name),
                &CellName {
                    source: None,
                    cell: cell.clone(),
                    metadata: NameMetadata::new(
                        c.store.name_owner(Some(location))?,
                        NameProvenance::Declaration {
                            kind: NameKind::DimensionDeclaration,
                            reference: token.clone(),
                            exported_at: None,
                            publication: Publication {
                                definition: location.clone(),
                                doc: c.store.name_documentation(location, doc.as_deref())?,
                                explicit_doc: doc,
                            },
                        },
                    ),
                },
            )
        })?;
        self.values.insert(token, AddressValue::Cell(cell.clone()));
        let composition = compose_current_names(&cell, std::iter::empty())?;
        crate::context::with(|c| {
            c.store
                .cell_bind_composition(cell, composition, c.store.name_owner(Some(location))?)
        })
    }
}
