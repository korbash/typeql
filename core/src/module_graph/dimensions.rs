//! Dimension definition cells and their current composition.
use super::*;
use crate::lua_boundary::{DimensionInput, ExpressionSite};
use crate::storage::CellInput;

impl Graph {
    fn dimension_inputs(
        &self,
        arguments: usize,
        parent: Option<DimensionInput>,
    ) -> Result<Vec<CellInput>> {
        match (arguments, parent) {
            (0, None) => Ok(vec![]),
            (1, Some(parent)) => Ok(vec![CellInput::Cell(self.syntax_cell(parent)?)]),
            (1, None) => {
                Err("dimension parent must be a built-in or declared base dimension".into())
            }
            _ => Err("tq.dimension expects zero arguments or one base dimension".into()),
        }
    }

    pub(super) fn check_local_parent(
        &mut self,
        site: &ExpressionSite,
        arguments: usize,
        parent: Option<DimensionInput>,
    ) -> Result<()> {
        let inputs = self.dimension_inputs(arguments, parent)?;
        // A root has no parent that could later become invalid. Its check
        // only serves as a structural input to local subsets in this packet.
        let site_to_keep = site.location.as_ref().filter(|_| !inputs.is_empty());
        let cell = complete(CellFormula {
            operation: Operation::CheckDimensionParent,
            inputs,
        })?;
        if let Some(location) = site_to_keep {
            self.keep_local_check(cell, location)?;
        }
        self.values
            .insert(site.reference.clone(), AddressValue::Cell(cell));
        Ok(())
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
            parent_location,
            location: _,
            anchor,
        } = declaration;
        crate::context::with(|c| {
            c.store
                .cell_check_dimension_declaration(&namespace, &name, &token)
        })?;

        let inputs = self.dimension_inputs(arguments, parent)?;
        let related = parent_location
            .filter(|_| !inputs.is_empty())
            .into_iter()
            .map(Into::into)
            .collect();
        let cell = complete_at(
            CellFormula {
                operation: Operation::Dimension {
                    declaration: crate::semantic_plan::identity::NominalDeclKey {
                        namespace: namespace.clone(),
                        name: name.clone(),
                    },
                },
                inputs,
            },
            location,
            related,
            &name,
        )?;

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
