//! Exact-domain metric publications lower scoped declarations to immutable cells.
use super::*;
use crate::lua_boundary::{FieldPublication, FormulaPublication, MetricPublication};
use crate::semantic_plan::identity::MetricDeclKey;
use crate::storage::{CellInput, CellNameKey};

impl Graph {
    pub(super) fn publish_field(&mut self, field: FieldPublication) -> Result<()> {
        self.publish_metric(field.declaration, true, false, field.domain_location, |graph, key, domain| {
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
        self.publish_metric(formula.declaration, false, false, None, |graph, _, domain| {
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
        field: bool,
        generated: bool,
        domain_location: Option<DeclarationLocation>,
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
            if field && !name.as_bytes().split_first().is_some_and(|(first, rest)| {
                (first.is_ascii_alphabetic() || *first == b'_')
                    && rest.iter().all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
            }) {
                return Err("invalid metric name".into());
            }
            let namespace = match namespace {
                Some(namespace) => namespace,
                None => {
                    self.default_metric_namespace(access_path.as_deref().unwrap_or(&location.path))?
                }
            };
            let domain = self.syntax_cell(domain)?;
            let domain_key = match crate::context::with(|c| c.store.cell_dimension_domain(&domain))?
            {
                Some(owner) => owner.key()?,
                // Keep a failed generated projection subscribed to the group recipe.
                // Names retarget it to the exact domain once the inputs resolve.
                None if generated => domain,
                None => return Err("metric domain must be a dimension".into()),
            };
            let key = MetricDeclKey {
                namespace,
                name: name.clone(),
                domain: domain_key,
            };
            if generated
                && crate::context::with(|c| {
                    let Some(previous) = c.store.cell_equal_metric_candidate(&key, &domain)? else {
                        return Ok::<_, CoreError>(false);
                    };
                    if previous.metadata.owner() != c.store.name_owner(Some(&location))?.declared_by
                    {
                        return Ok(false);
                    }
                    let Some(formula) = c.store.cell_formula(&previous.cell)? else {
                        return Ok(false);
                    };
                    let Some(CellInput::Cell(body)) = formula.inputs.get(1) else {
                        return Ok(false);
                    };
                    Ok(c.store
                        .cell_formula(body)?
                        .is_some_and(|body| match body.operation {
                            Operation::GroupKey(role) => role == name,
                            Operation::CubeLevel => name == "level",
                            _ => false,
                        }))
                })?
            {
                return Ok(None);
            }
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
            let cell = complete_at(
                build(self, &key, domain)?,
                &location,
                domain_location.into_iter().map(Into::into).collect(),
                &name,
            )?;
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
                            explicit_doc: field.then_some(doc).flatten(),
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
            Ok(Some(AddressValue::Published {
                cell,
                key: key.name_key(),
            }))
        };
        let value = match publish() {
            Ok(Some(result)) => result,
            Ok(None) => return Ok(()),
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

    pub(super) fn publish_group_projection(
        &mut self,
        declaration: MetricPublication,
        projection: Operation,
    ) -> Result<()> {
        self.publish_metric(declaration, false, true, None, |_, _, domain| {
            let body = complete(CellFormula {
                operation: projection,
                inputs: vec![CellInput::Cell(domain)],
            })?;
            Ok(CellFormula {
                operation: Operation::Formula {
                    unique: false,
                    cube_measure: false,
                },
                inputs: vec![CellInput::Cell(domain), CellInput::Cell(body)],
            })
        })
    }

    pub(super) fn default_metric_namespace(&self, path: &str) -> Result<String> {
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

impl Graph {
    pub(super) fn prepare_export_fields<'a>(
        &self,
        domain: &CellId,
        fields: impl Iterator<Item = (&'a str, &'a CellId)>,
        namespace: Option<&str>,
        location: &DeclarationLocation,
    ) -> Result<Vec<(MetricDeclKey, CellId)>> {
        use crate::scope::{FileScope, Import};
        use crate::semantic_plan::{evaluation::Evaluator, values::Value};
        let mut fields = fields.peekable();
        if fields.peek().is_none() {
            return Ok(Vec::new());
        }
        let namespace = if let Some(namespace) = namespace {
            namespace.to_owned()
        } else {
            self.default_metric_namespace(&location.path)?
        };
        let domain_key = crate::context::with(|c| c.store.cell_dimension_domain(domain))?
            .ok_or("prepared fields require a dimension")?
            .key()?;
        let scope = FileScope {
            imports: vec![Import { namespace: namespace.clone().into(), views: vec![] }],
        };
        let mut evaluator = cell_evaluator()?;
        crate::context::with(|c| {
            let mut fetch = |cell: &CellId| {
                Ok((
                    c.store.cell_formula(cell)?.ok_or("missing prepared field formula")?,
                    c.store.cell_result_required(cell)?,
                ))
            };
            fields.map(|(name, cell)| {
                let key = MetricDeclKey { namespace: namespace.clone(), name: name.into(), domain: domain_key.clone() };
                if let Value::Error(cause) = c.store.cell_result_required(cell)?.value {
                    return Err(cause.into());
                }
                c.store.cell_check_metric_declaration(&key, domain)?;
                let (visible, _) = Evaluator::visible_metrics(
                    &scope,
                    Some(name),
                    &mut |key| c.store.cell_selector_bindings(key),
                    &mut fetch,
                )?;
                let mut family = Vec::new();
                for (binding, _) in visible {
                    if binding.domain().is_none() { continue; }
                    if c.store.saved_name_context().is_some_and(|(owner, _)| c.store.cell_declaration_retiring(&owner, &binding)) {
                        continue;
                    }
                    family.extend(c.store.cell_selector_bindings(&binding)?.into_iter().map(|binding| binding.cell));
                }
                family.push(cell.clone());
                evaluator.check_metric_domains(&namespace.clone().into(), name, family.iter(), &mut fetch)?;
                Ok((key, cell.clone()))
            }).collect()
        })
    }
}
