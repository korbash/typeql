//! Exact-domain metric publications lower scoped declarations to immutable cells.
use super::declaration_syntax;
use super::*;
use crate::lua_boundary::{FieldPublication, FormulaPublication, LuaDatum, MetricPublication};
use crate::semantic_plan::identity::MetricDeclKey;
use crate::storage::{CellInput, CellNameKey, ProjectName};

#[cfg(test)]
mod field_when;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PublicationKind {
    Formula,
    Property,
    BaseKey,
}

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
            let mut result = self.syntax_cell(
                returns.ok_or("source metric requires a declared result dimension")?,
            )?;
            let mut inverse = None;
            let mut local_key = false;
            let mut doc = None;
            let mut when = None;
            if let Some(options) = options.as_ref().filter(|options| !options.is_null()) {
                let options =
                    declaration_syntax::options(options, "declare options must be a table")?;
                declaration_syntax::option_names(
                    options,
                    &["inverse", "key", "doc", "when"],
                    "declare",
                )?;
                if let Some(option) = declaration_syntax::option(options, "when") {
                    if option.scalar().is_none() && option.reference().is_none() {
                        return Err("declare option when expects a Bool expression".into());
                    }
                    when = Some(self.scalar_argument(option)?);
                }
                if let Some(option) = declaration_syntax::option(options, "inverse") {
                    inverse = match option.scalar().map(|value| &value.value) {
                        Some(LuaDatum::Boolean(value)) => Some(*value),
                        _ => return Err("declare option inverse must be a boolean".into()),
                    };
                }
                if let Some(option) = declaration_syntax::option(options, "key") {
                    local_key = match option.scalar().map(|value| &value.value) {
                        Some(LuaDatum::Boolean(value)) => *value,
                        _ => return Err("declare option key must be a boolean".into()),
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
            let mut key_name = None;
            let kind = if local_key {
                if inverse == Some(false) || when.is_some() {
                    return Err("key = true cannot be combined with inverse = false or when".into());
                }
                PublicationKind::BaseKey
            } else {
                let store = &crate::context::current().store;
                if let Some((key, wrapper)) =
                    Self::field_reference(result, None, &mut store.fetch())?
                {
                    if let Some(keys) =
                        Self::history_identity_type(&key, &mut store.names(), &mut store.fetch())?
                    {
                        result = Self::wrap_field_type(keys, wrapper)?;
                        key_name = Some(key);
                    }
                }
                PublicationKind::Property
            };
            Ok((
                result,
                inverse.unwrap_or(local_key),
                doc,
                when,
                key_name,
                kind,
            ))
        })();
        let (result, inverse, doc, when, key_name, kind) = match options {
            Ok(valid) => valid,
            Err(error) if !error.invalidates_command() => {
                return self.constructor_error(&site, &declaration.name, error.to_string());
            }
            Err(error) => return Err(error),
        };
        // Keep both the declared type and the predicate as ordinary cell
        // inputs. A change to either retypes the field in the name wave.
        self.publish_metric(declaration, kind, domain_location, doc, |_, key, domain| {
            let result = if kind == PublicationKind::BaseKey {
                complete(CellFormula {
                    operation: Operation::BaseKeyType,
                    inputs: vec![CellInput::Cell(domain), CellInput::Cell(result)],
                })?
            } else {
                result
            };
            let mut inputs = vec![CellInput::Cell(domain), CellInput::Cell(result)];
            inputs.extend(when.map(CellInput::Cell));
            inputs.extend(key_name.map(CellInput::Name));
            Ok(CellFormula {
                operation: Operation::SourceField {
                    key: key.clone(),
                    #[cfg(test)]
                    fixture_identity: false,
                    unique: inverse,
                },
                inputs,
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
        // A local result can prepare fields before its symbolic inputs
        // are available. Keep their formula recipes for the name wave.
        if declaration.name != "_value" && self.local_dimension(domain, declaration.qualified)? {
            return self.prepare_field(&site, next, domain, formula);
        }
        let published = matches!(receiver, CellInput::Name(_)) || declaration.namespace.is_some();
        let preserve = match receiver {
            CellInput::Name(key) => AddressValue::Published { key, cell: domain },
            CellInput::Cell(cell) => AddressValue::Cell(cell),
        };
        if self.error_message(&domain)?.is_some() && declaration.name != "_value" && !published {
            self.values.insert(reference, preserve.clone());
            self.values.insert(next, preserve);
            return Ok(());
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
                PublicationKind::Formula,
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
            let domain_key = match crate::context::with(|c| c.store.cell_dimension_domain(&domain))?
            {
                Some(domain) => domain.key()?,
                None if self.error_message(&domain)?.is_some() => domain,
                None => return Err("display setting requires a dimension".into()),
            };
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
                let owner = c.store.name_owner(Some(&location))?;
                let key =
                    CellNameKey::Project(crate::storage::ProjectName::DisplayValue(domain_key));
                if c.store.cell_get_name(&key)?.is_some() {
                    return Err("duplicate _value display setting for dimension".into());
                }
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
        kind: PublicationKind,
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
            anchor,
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
            let mut domain = self.syntax_cell(domain)?;
            // Strip a *local* branch descriptor, never a named import. The
            // latter is the dependency that follows a later alias rebind.
            if kind != PublicationKind::Formula
                && matches!(
                    crate::context::with(|c| c.store.formula(&domain))?.map(|f| f.operation),
                    Some(Operation::PreparedFields(_))
                )
            {
                let store = &crate::context::current().store;
                let owner = crate::history::unwrapped(domain, &mut store.fetch())?;
                if matches!(
                    store.formula(&owner)?.map(|f| f.operation),
                    Some(Operation::HistoryBranch(_))
                ) {
                    domain = owner;
                }
            }
            let failed_domain = self.error_message(&domain)?.is_some();
            let domain_key = match crate::context::with(|c| c.store.cell_dimension_domain(&domain))?
            {
                Some(owner) => owner.key()?,
                // The failed domain cell is the exact key of this declaration.
                None if failed_domain => domain,
                None if kind != PublicationKind::Formula => {
                    return Err("metric domain must be a dimension".into())
                }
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
            let mut check = |address: &CellNameKey| -> Result<Option<CellName>> {
                let store = &crate::context::current().store;
                let Err(error) = store.cell_check_export(address, None) else {
                    return Ok(None);
                };
                // Another receiver of this module whose domain is proved equal
                // to the holder's: the publication waits at its parked address
                // and follows its own domain, as when a warm rebuild makes two
                // domains equal (architecture §3.4).
                match store.cell_get_name(address)? {
                    Some(holder) if self.parks_behind(&holder, &location, domain)? => {
                        Ok(Some(holder))
                    }
                    Some(previous) => {
                        related.extend(previous.metadata.related(None));
                        related.push(location.clone().into());
                        Err(error)
                    }
                    None => Err(error),
                }
            };
            // Check both addresses before publishing either. They point at
            // one field, retire in the same draft and rekey together.
            let waiting = check(&key.name_key())?;
            let base_key = if kind == PublicationKind::BaseKey {
                let address = CellNameKey::Project(ProjectName::BaseKey(domain_key));
                let holder = check(&address)?;
                Some((address, holder))
            } else {
                None
            };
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
                            anchor: anchor.into(),
                            definition: location.clone(),
                            doc: match explicit_doc {
                                Some(text) => PublicationDoc::Explicit(text),
                                None => PublicationDoc::source(
                                    c.store.source_documentation(&location, anchor)?,
                                ),
                            },
                        },
                    },
                );
                let value = CellName {
                    source: None,
                    cell: cell.clone(),
                    metadata,
                };
                let put = |address: &CellNameKey, value: &CellName, holder: &Option<CellName>| {
                    match holder {
                        Some(holder) => c.store.cell_park_duplicate(address, value, holder),
                        None => c.store.cell_put_name(address, value),
                    }
                };
                put(&key.name_key(), &value, &waiting)?;
                if let Some((address, holder)) = &base_key {
                    put(
                        address,
                        &CellName {
                            source: None,
                            cell,
                            metadata: NameMetadata::new(
                                value.metadata.owner_origin(),
                                NameProvenance::BaseKey(location.clone()),
                            ),
                        },
                        holder,
                    )?;
                }
                Ok::<_, crate::CoreError>(())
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
                .formula(&binding.cell)?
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
        let mut fields = fields.peekable();
        if fields.peek().is_none() {
            return Ok(Vec::new());
        }
        let namespace = if let Some(namespace) = namespace {
            namespace.to_owned()
        } else {
            self.default_metric_namespace(&location.path)?
        };
        let domain_ready = self.error_message(domain)?.is_none();
        let domain_key = match crate::context::with(|c| c.store.cell_dimension_domain(domain))? {
            Some(domain) => domain.key()?,
            None if !domain_ready => *domain,
            None => return Err("prepared fields require a dimension".into()),
        };
        crate::context::with(|c| {
            fields
                .map(|(name, cell)| {
                    if domain_ready {
                        if let crate::semantic_plan::values::Value::Error(cause) =
                            c.store.require_result(cell)?.value
                        {
                            return Err(cause.into());
                        }
                    }
                    let key = MetricDeclKey {
                        namespace: namespace.clone(),
                        name: name.into(),
                        domain: domain_key.clone(),
                    };
                    c.store.cell_check_metric_declaration(&key)?;
                    Ok((key, cell.clone()))
                })
                .collect()
        })
    }
}

impl Graph {
    /// A duplicate key of this module published on another receiver: the
    /// domains are only proved equal, so the publication is kept parked.
    fn parks_behind(
        &self,
        holder: &CellName,
        location: &DeclarationLocation,
        domain: CellId,
    ) -> Result<bool> {
        crate::context::with(|c| {
            if holder.metadata.owner() != c.store.name_owner(Some(location))?.declared_by {
                return Ok(false);
            }
            let Some(formula) = c.store.formula(&holder.cell)? else {
                return Ok(false);
            };
            Ok(
                crate::semantic_plan::domains::Domain::declaration_cell(&formula)
                    .is_some_and(|receiver| receiver != domain),
            )
        })
    }
}
