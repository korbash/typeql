//! Exact-domain metric publications lower scoped declarations to immutable cells.
use super::declaration_syntax;
use super::*;
use crate::lua_boundary::{FieldPublication, FormulaPublication, LuaDatum, MetricPublication};
use crate::semantic_plan::identity::MetricDeclKey;
use crate::storage::{CellInput, CellNameKey};

impl Graph {
    pub(super) fn publish_field(&mut self, field: FieldPublication) -> Result<()> {
        let FieldPublication {
            declaration,
            returns,
            domain_location,
            options,
        } = field;
        let site = crate::lua_boundary::ExpressionSite {
            reference: declaration.reference.clone(),
            location: Some(declaration.location.clone()),
        };
        let options = (|| -> Result<_> {
            let result = self.syntax_cell(
                returns.ok_or("source metric requires a declared result dimension")?,
            )?;
            let mut inverse = false;
            let mut doc = None;
            if let Some(options) = options.as_ref().filter(|options| !options.is_null()) {
                let options =
                    declaration_syntax::options(options, "declare options must be a table")?;
                declaration_syntax::option_names(options, &["inverse", "doc"], "declare")?;
                if let Some(option) = declaration_syntax::option(options, "inverse") {
                    inverse = match option.scalar().map(|value| &value.value) {
                        Some(LuaDatum::Boolean(value)) => *value,
                        _ => return Err("declare option inverse must be a boolean".into()),
                    };
                }
                if let Some(option) = declaration_syntax::option(options, "doc") {
                    doc = Some(
                        option
                            .string()
                            .ok_or("declare option doc must be a string")?
                            .to_owned(),
                    );
                }
            }
            Ok((result, inverse, doc))
        })();
        let (result, inverse, doc) = match options {
            Ok(valid) => valid,
            Err(error) if !error.invalidates_command() => {
                return self.constructor_error(&site, &declaration.name, error.to_string());
            }
            Err(error) => return Err(error),
        };
        if self.error_message(&result)?.is_some() {
            // The invalid result expression already owns its diagnostic.
            self.values
                .insert(declaration.reference, AddressValue::Cell(result));
            return Ok(());
        }
        self.publish_metric(declaration, true, domain_location, doc, |_, key, domain| {
            Ok(CellFormula {
                operation: Operation::SourceField {
                    key: key.clone(),
                    #[cfg(test)]
                    fixture_identity: false,
                    unique: inverse,
                },
                inputs: vec![CellInput::Cell(domain), CellInput::Cell(result)],
            })
        })
    }

    pub(super) fn publish_formula(&mut self, formula: FormulaPublication) -> Result<()> {
        use crate::storage::CellInput;
        let declaration = &formula.declaration;
        let reference = declaration.reference.clone();
        let next = format!("{reference}:receiver");
        let receiver = self.returned_reference(declaration.domain.clone())?;
        let domain = self.syntax_cell(declaration.domain.clone())?;
        let site = crate::lua_boundary::ExpressionSite {
            reference: reference.clone(),
            location: Some(declaration.location.clone()),
        };
        let preserve = match receiver {
            CellInput::Name(key) => AddressValue::Published { key, cell: domain },
            CellInput::Cell(cell) => AddressValue::Cell(cell),
        };
        // A publication with an explicit namespace keeps its name and
        // diagnostic; its value carries the original cause of the domain.
        // Without one, an invalid receiver cannot tell a local field from a
        // publication, and the domain already reports the cause.
        if self.error_message(&domain)?.is_some()
            && (declaration.name == "_value" || declaration.namespace.is_none())
        {
            self.values.insert(reference, preserve.clone());
            self.values.insert(next, preserve);
            return Ok(());
        }
        if declaration.name != "_value" && self.local_dimension(domain, declaration.qualified)? {
            return self.prepare_field(&site, next, domain, formula);
        }
        if declaration.name == "_value" {
            if declaration.qualified {
                self.constructor_error(
                    &site,
                    "_value",
                    "cannot set _value through a qualified receiver".into(),
                )?;
            } else {
                self.publish_display_value(formula)?;
            }
        } else {
            self.publish_metric(
                formula.declaration,
                false,
                None,
                None,
                |graph, _, domain| {
                    let body = graph.syntax_cell(formula.formula.reference)?;
                    Ok(CellFormula {
                        operation: Operation::Formula { unique: false },
                        inputs: vec![CellInput::Cell(domain), CellInput::Cell(body)],
                    })
                },
            )?;
        }
        self.values.insert(next, preserve);
        Ok(())
    }

    fn publish_display_value(&mut self, publication: FormulaPublication) -> Result<()> {
        let declaration = publication.declaration;
        let location = declaration.location;
        let publish = || -> Result<CellId> {
            if let Some(namespace) = &declaration.namespace {
                crate::storage::NameNamespace::check_publication(namespace)?;
            }
            let domain = self.syntax_cell(declaration.domain)?;
            let bounds = crate::context::with(|c| c.store.cell_dimension_domain(&domain))?
                .ok_or("display setting requires a dimension")?;
            let body = self.syntax_cell(publication.formula.reference)?;
            let cell = complete_at(
                CellFormula {
                    operation: Operation::DisplayFormula,
                    inputs: vec![CellInput::Cell(domain), CellInput::Cell(body)],
                },
                &location,
                Vec::new(),
                "_value",
            )?;
            crate::context::with(|c| {
                use crate::semantic_plan::values::StaticType;
                let result = c.store.cell_result_required(&cell)?;
                let StaticType::Metric(_) = result.r#type else {
                    // The formula evaluator already recorded the error.
                    return Ok(cell);
                };
                let owner = c.store.name_owner(Some(&location))?;
                if c.store.cell_display_value(&bounds)?.is_some() {
                    return Err("duplicate _value display setting for dimension".into());
                }
                let key =
                    CellNameKey::Project(crate::storage::ProjectName::DisplayValue(bounds.key()?));
                c.store.cell_put_name(
                    &key,
                    &CellName {
                        source: None,
                        cell,
                        metadata: NameMetadata::new(
                            owner,
                            NameProvenance::DisplayValue(location.clone()),
                        ),
                    },
                )?;
                Ok(cell)
            })
        };
        let cell = match publish() {
            Ok(cell) => cell,
            Err(error) if !error.invalidates_command() => complete_at(
                CellFormula {
                    operation: Operation::Error(error.to_string()),
                    inputs: vec![],
                },
                &location,
                Vec::new(),
                "_value",
            )?,
            Err(error) => return Err(error),
        };
        self.values
            .insert(declaration.reference, AddressValue::Cell(cell));
        Ok(())
    }

    fn publish_metric(
        &mut self,
        declaration: MetricPublication,
        field: bool,
        domain_location: Option<DeclarationLocation>,
        explicit_doc: Option<String>,
        build: impl FnOnce(&Self, &MetricDeclKey, CellId) -> Result<CellFormula>,
    ) -> Result<()> {
        let MetricPublication {
            reference,
            namespace,
            name,
            domain,
            location,
            access_path,
            qualified,
        } = declaration;
        let mut related = Vec::new();
        let publish = || -> Result<_> {
            if name == "_value" {
                return Err("_value is reserved for fact display".into());
            }
            if !super::formulas::identifier(&name) {
                return Err("invalid metric name".into());
            }
            if qualified && namespace.is_none() {
                return Err("cannot publish through a namespace view".into());
            }
            let domain = self.syntax_cell(domain)?;
            let failed_domain = self.error_message(&domain)?.is_some();
            let domain_key = match crate::context::with(|c| c.store.cell_dimension_domain(&domain))?
            {
                Some(owner) => owner.key()?,
                // The failed domain cell is the exact key of this declaration.
                None if failed_domain => domain,
                None if field => return Err("metric domain must be a dimension".into()),
                None => return Err("metric receiver must be a dimension".into()),
            };
            let namespace = match namespace {
                Some(namespace) => namespace,
                None => {
                    self.default_metric_namespace(access_path.as_deref().unwrap_or(&location.path))?
                }
            };
            let key = MetricDeclKey {
                namespace,
                name: name.clone(),
                domain: domain_key,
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
            let cell = complete_at_subject(
                build(self, &key, domain)?,
                &location,
                domain_location.into_iter().map(Into::into).collect(),
                crate::storage::DiagnosticSubject::Name(key.name_key()),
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
                            doc: match explicit_doc {
                                Some(text) => PublicationDoc::Explicit(text),
                                None => {
                                    PublicationDoc::source(c.store.source_documentation(&location)?)
                                }
                            },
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
            imports: vec![Import {
                namespace: namespace.clone().into(),
                views: vec![],
            }],
        };
        let mut evaluator = cell_evaluator()?;
        crate::context::with(|c| {
            let mut fetch = |cell: &CellId| {
                Ok((
                    c.store
                        .cell_formula(cell)?
                        .ok_or("missing prepared field formula")?,
                    c.store.cell_result_required(cell)?,
                ))
            };
            fields
                .map(|(name, cell)| {
                    let key = MetricDeclKey {
                        namespace: namespace.clone(),
                        name: name.into(),
                        domain: domain_key.clone(),
                    };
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
                        if binding.domain().is_none() {
                            continue;
                        }
                        if c.store.saved_name_context().is_some_and(|(owner, _)| {
                            c.store.cell_declaration_retiring(&owner, &binding)
                        }) {
                            continue;
                        }
                        family.extend(
                            c.store
                                .cell_selector_bindings(&binding)?
                                .into_iter()
                                .map(|binding| binding.cell),
                        );
                    }
                    family.push(cell.clone());
                    evaluator.check_metric_domains(
                        &namespace.clone().into(),
                        name,
                        family.iter(),
                        &mut fetch,
                    )?;
                    Ok((key, cell.clone()))
                })
                .collect()
        })
    }
}
