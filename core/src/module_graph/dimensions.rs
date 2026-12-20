//! Dimension definition cells and their current composition.
use super::*;
use crate::lua_boundary::{DimensionInput, ExpressionSite, LuaArgument};
use crate::semantic_plan::identity::{MetricDeclKey, NominalDeclKey, BASE_KEY_FIELD};
use crate::storage::{CellInput, CellNameKey, ProjectName};

enum DimensionKind {
    Root { key_type: CellId },
    Subset { parent: CellId },
}

impl Graph {
    fn dimension_kind(
        &self,
        arguments: usize,
        parent: Option<DimensionInput>,
        options: Option<LuaArgument>,
    ) -> Result<DimensionKind> {
        use super::declaration_syntax;
        let expected =
            "tq.dimension expects {key = type} for a root or a base dimension for a subset";
        match (arguments, parent, options) {
            (1, Some(parent), None) => Ok(DimensionKind::Subset {
                parent: self.syntax_cell(parent)?,
            }),
            (1, None, Some(options)) => {
                let entries = declaration_syntax::options(&options, expected)?;
                declaration_syntax::option_names(entries, &["key"], "tq.dimension")?;
                let key = declaration_syntax::option(entries, "key")
                    .and_then(LuaArgument::dimension)
                    .ok_or("tq.dimension requires a key type")?;
                let key_type = complete(CellFormula {
                    operation: Operation::BaseKeyType,
                    inputs: vec![CellInput::Cell(self.syntax_cell(key.clone())?)],
                })?;
                Ok(DimensionKind::Root { key_type })
            }
            _ => Err(expected.into()),
        }
    }

    pub(super) fn check_local_parent(
        &mut self,
        site: &ExpressionSite,
        arguments: usize,
        parent: Option<DimensionInput>,
        options: Option<LuaArgument>,
    ) -> Result<()> {
        // A local root has no nominal identity. Its key is still checked,
        // including changes in the named type after a saved rebuild.
        let kind = self.dimension_kind(arguments, parent, options)?;
        let inputs = match kind {
            DimensionKind::Root { .. } => vec![],
            DimensionKind::Subset { parent } => vec![CellInput::Cell(parent)],
        };
        let cell = complete(CellFormula {
            operation: Operation::CheckDimensionParent,
            inputs,
        })?;
        if let Some(location) = &site.location {
            let check = match kind {
                DimensionKind::Root { key_type } => key_type,
                DimensionKind::Subset { .. } => cell,
            };
            self.keep_local_check(check, location)?;
        }
        self.values
            .insert(site.reference.clone(), AddressValue::Cell(cell));
        Ok(())
    }

    fn base_key(
        root: &NominalDeclKey,
        domain: CellId,
        key_type: CellId,
        location: &DeclarationLocation,
    ) -> Result<(CellNameKey, CellName)> {
        let domain_key = root.root_domain_key()?;
        let address = CellNameKey::Project(ProjectName::BaseKey(domain_key));
        // One private, name-tracked field per independent root. There is
        // no public property whose visibility or alias could change the key.
        let cell = complete_at_subject(
            CellFormula {
                operation: Operation::SourceField {
                    key: MetricDeclKey {
                        namespace: root.namespace.clone(),
                        name: BASE_KEY_FIELD.into(),
                        domain: domain_key,
                    },
                    #[cfg(test)]
                    fixture_identity: false,
                    unique: true,
                },
                inputs: vec![CellInput::Cell(domain), CellInput::Cell(key_type)],
            },
            location,
            Vec::new(),
            crate::storage::DiagnosticSubject::Name(address.clone()),
        )?;
        let owner = crate::context::with(|c| c.store.name_owner(Some(location)))?;
        Ok((
            address,
            CellName {
                cell,
                source: None,
                metadata: NameMetadata::new(owner, NameProvenance::BaseKey(location.clone())),
            },
        ))
    }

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
        let crate::lua_boundary::DimensionDeclaration {
            reference: token,
            name,
            namespace,
            arguments,
            parent,
            options,
            parent_location,
            location: _,
            anchor,
        } = declaration;
        crate::context::with(|c| {
            c.store
                .cell_check_dimension_declaration(&namespace, &name, &token)
        })?;

        let kind = self.dimension_kind(arguments, parent, options)?;
        let root = NominalDeclKey {
            namespace: namespace.clone(),
            name: name.clone(),
        };
        let inputs = match kind {
            DimensionKind::Root { .. } => vec![],
            DimensionKind::Subset { parent } => vec![CellInput::Cell(parent)],
        };
        let related = parent_location
            .filter(|_| !inputs.is_empty())
            .into_iter()
            .map(Into::into)
            .collect();
        let cell = complete_at(
            CellFormula {
                operation: Operation::Dimension {
                    declaration: root.clone(),
                },
                inputs,
            },
            location,
            related,
            &name,
        )?;

        let key = match kind {
            DimensionKind::Root { key_type } => {
                Some(Self::base_key(&root, cell, key_type, location)?)
            }
            DimensionKind::Subset { .. } => None,
        };
        crate::context::with(|c| {
            if let Some((address, key)) = key {
                c.store.cell_put_name(&address, &key)?;
            }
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
                                anchor: anchor.into(),
                                definition: location.clone(),
                                doc: PublicationDoc::source(
                                    c.store.source_documentation(location, anchor)?,
                                ),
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
