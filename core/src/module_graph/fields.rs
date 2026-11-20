//! Exact-domain metric publications lower scoped declarations to immutable cells.
use super::*;
use crate::lua_boundary::{FieldPublication, FormulaPublication, MetricPublication};
use crate::semantic_plan::identity::MetricDeclKey;
use crate::storage::{CellInput, CellNameKey};

impl Graph {
    pub(super) fn publish_field(&mut self, field: FieldPublication) -> Result<()> {
        self.publish_metric(field.declaration, true, |graph, key, domain| {
            let mut result = graph.syntax_cell(field.returns)?;
            if field.nullable {
                result = graph.nullable_type_input(result)?;
            }
            use cell_operation::FieldKind;
            let kind = if field.identity {
                FieldKind::Identity
            } else if field.inverse_alias {
                FieldKind::IdentityRepresentation
            } else {
                FieldKind::Source
            };
            Ok(CellFormula {
                operation: Operation::SourceField {
                    key: key.clone(),
                    kind,
                    unique: field.unique,
                    unused: field.unused,
                },
                inputs: vec![CellInput::Cell(domain), CellInput::Cell(result)],
            })
        })
    }

    pub(super) fn publish_formula(&mut self, formula: FormulaPublication) -> Result<()> {
        self.publish_metric(formula.declaration, false, |graph, _, domain| {
            let body = graph.syntax_cell(formula.formula.reference)?;
            let mut inputs = vec![CellInput::Cell(domain), CellInput::Cell(body)];
            if let Some(returns) = formula.returns {
                inputs.push(CellInput::Cell(graph.syntax_cell(returns)?));
            }
            Ok(CellFormula {
                operation: Operation::Formula {
                    unique: formula.unique,
                    cube_measure: formula.cube_measure,
                },
                inputs,
            })
        })
    }

    fn publish_metric(
        &mut self,
        declaration: MetricPublication,
        explicit_doc: bool,
        build: impl FnOnce(&Self, &MetricDeclKey, CellId) -> Result<CellFormula>,
    ) -> Result<()> {
        let MetricPublication {
            reference,
            namespace,
            name,
            domain,
            doc,
            location,
            access_path,
        } = declaration;
        let mut related = Vec::new();
        let publish = || -> Result<_> {
            let namespace = match namespace {
                Some(namespace) => namespace,
                None => {
                    self.default_metric_namespace(access_path.as_deref().unwrap_or(&location.path))?
                }
            };
            let domain = self.syntax_cell(domain)?;
            let owner = crate::context::with(|c| c.store.cell_dimension_domain(&domain))?
                .ok_or("metric domain must be a dimension")?;
            let key = MetricDeclKey {
                namespace,
                name: name.clone(),
                domain: owner.key()?,
            };
            if let Err(error) =
                crate::context::with(|c| c.store.cell_check_metric_declaration(&key, &domain))
            {
                if matches!(&error, CoreError::Semantic(error) if error.kind == crate::error::SemanticErrorKind::DuplicateDeclaration)
                {
                    if let Some(previous) = crate::context::with(|c| {
                        c.store.cell_equal_metric_candidate(&key, &domain)
                    })? {
                        related.extend(previous.metadata.related(None));
                        related.push(location.clone().into());
                    }
                }
                return Err(error);
            }
            let cell = complete_at(build(self, &key, domain)?, &location, Vec::new(), &name)?;
            crate::context::with(|c| {
                let metadata = NameMetadata::new(
                    c.store.name_owner(Some(&location))?,
                    NameProvenance::Declaration {
                        kind: NameKind::MetricDeclaration,
                        reference: reference.clone(),
                        exported_at: None,
                        publication: Publication {
                            definition: location.clone(),
                            doc: c.store.name_documentation(&location, doc.as_deref())?,
                            explicit_doc: explicit_doc.then_some(doc).flatten(),
                        },
                    },
                );
                c.store.cell_put_name(
                    &key.name_key(),
                    &CellName {
                        source: None,
                        cell: cell.clone(),
                        metadata,
                    },
                )
            })?;
            self.validate_family_at(&location, &key.namespace, Some(&name))?;
            Ok(AddressValue::Published {
                cell,
                key: key.name_key(),
            })
        };
        let value = match publish() {
            Ok(result) => result,
            Err(error) if !error.invalidates_command() => AddressValue::Cell(complete_at(
                CellFormula {
                    operation: Operation::Error(error.to_string()),
                    inputs: vec![],
                },
                &location,
                related,
                &name,
            )?),
            Err(error) => return Err(error),
        };
        self.values.insert(reference, value);
        Ok(())
    }

    fn default_metric_namespace(&self, path: &str) -> Result<String> {
        crate::context::with(|c| {
            let path = c.store.canonical_file_path(path);
            let key = CellNameKey::Project(crate::storage::ProjectName::DefaultNamespace(path));
            let binding = c.store.cell_get_name(&key)?.filter(|binding| {
                !c.store.saved_name_context().is_some_and(|(owner, _)| {
                    binding.metadata.owner() == owner
                        && c.store.cell_declaration_retiring(&owner, &key)
                })
            });
            let Some(binding) = binding else {
                return Err(
                    "metric publication requires set_default_namespace or with_namespace".into(),
                );
            };
            match c
                .store
                .cell_formula(&binding.cell)?
                .map(|formula| formula.operation)
            {
                Some(Operation::Namespace(namespace)) => Ok(namespace),
                _ => Err(
                    "metric publication requires set_default_namespace or with_namespace".into(),
                ),
            }
        })
    }
}
