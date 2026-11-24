//! One store project and its namespace bindings.
use super::*;
use crate::storage::{CellNameKey as Key, ProjectName};

impl Graph {
    pub(super) fn validate_family_at(
        &self,
        location: &DeclarationLocation,
        namespace: &str,
        name: Option<&str>,
    ) -> Result<()> {
        let family = match name {
            Some(name) => Key::MetricFamily {
                namespace: namespace.into(),
                name: name.into(),
            },
            None => Key::NamespaceMembers {
                namespace: namespace.into(),
            },
        };
        let recipe = CellFormula {
            operation: Operation::MetricFamily {
                key: family,
                groups: None,
            },
            inputs: vec![],
        };
        let formula = cell_evaluator()?.select(
            &recipe,
            |key| crate::context::with(|c| c.store.cell_selector_bindings(key)),
            |id| {
                crate::context::with(|c| {
                    Ok((
                        c.store
                            .cell_formula(id)?
                            .ok_or("missing family candidate")?,
                        c.store.cell_result_required(id)?,
                    ))
                })
            },
        )?;
        let cell = complete_at(formula, location, Vec::new(), name.unwrap_or(""))?;
        crate::context::with(|c| {
            let module = c
                .store
                .saved_name_context()
                .map(|(module, _)| module)
                .unwrap_or_else(|| c.store.module_namespace(&location.path));
            let key = Key::MetricValidation {
                module,
                namespace: namespace.into(),
                name: name.map(str::to_owned),
            };
            c.store.cell_put_name(
                &key,
                &CellName {
                    source: None,
                    cell,
                    metadata: NameMetadata::new(
                        c.store.name_owner(Some(location))?,
                        NameProvenance::MetricValidation(location.clone()),
                    ),
                },
            )
        })
    }

    pub(crate) fn name_fact(&mut self, fact: crate::lua_boundary::NameFact) -> Result<()> {
        use crate::lua_boundary::NameFact;
        match fact {
            NameFact::Dimension(declaration) => self.dimension(declaration),
            NameFact::Binary(binary) => self.binary(binary),
            NameFact::Unary(unary) => self.unary(unary),
            NameFact::Member(member) => self.member(member),
            NameFact::Call(call) => self.call(call),
            NameFact::Sdk(construction) => self.sdk(construction),
            NameFact::Export(declaration) => self.export(declaration),
            NameFact::Namespace(declaration) => self.namespace(declaration),
            NameFact::Field(field) => self.publish_field(field),
            NameFact::Formula(formula) => self.publish_formula(formula),
            NameFact::FileScope { path, scope } => {
                crate::context::with(|c| c.store.check_executing_file(&path))?;
                self.file_scope(path, scope)
            }
            NameFact::DefaultNamespace {
                reference,
                path,
                top_level,
                namespace,
                location,
            } => {
                crate::context::with(|c| c.store.check_executing_file(&path))?;
                if !top_level {
                    return self.constructor_error(
                        &crate::lua_boundary::ExpressionSite {
                            reference,
                            location: Some(location),
                        },
                        "set_default_namespace",
                        "tq.set_default_namespace must be called at file top level".into(),
                    );
                }
                let Some(AddressValue::Namespace(namespace)) = namespace
                    .as_deref()
                    .and_then(|namespace| self.values.get(namespace))
                else {
                    return self.constructor_error(
                        &crate::lua_boundary::ExpressionSite {
                            reference,
                            location: Some(location),
                        },
                        "set_default_namespace",
                        "default requires an original namespace".into(),
                    );
                };
                let path = crate::context::with(|c| c.store.canonical_file_path(&path));
                crate::context::with(|c| {
                    let key = Key::Project(ProjectName::DefaultNamespace(path.clone()));
                    let cell = match c.store.cell_check_export(&key, None) {
                        Ok(_) => complete(CellFormula {
                            operation: Operation::Namespace(namespace.clone()),
                            inputs: vec![],
                        })?,
                        Err(error) if !error.invalidates_command() => {
                            // §7.2: the default namespace of a file is set once.
                            let first = c.store.cell_get_name(&key)?;
                            let message = match first.as_ref().and_then(|first| first.metadata.definition()) {
                                Some(first) => format!(
                                    "the default namespace of {path} is already set at line {}; tq.set_default_namespace is called once per file",
                                    first.line
                                ),
                                None => error.to_string(),
                            };
                            complete_at(
                                CellFormula {
                                    operation: Operation::Error(message),
                                    inputs: vec![],
                                },
                                &location,
                                first
                                    .into_iter()
                                    .flat_map(|first| first.metadata.related(None))
                                    .collect(),
                                "",
                            )?;
                            return Ok(());
                        }
                        Err(error) => return Err(error),
                    };
                    c.store.cell_put_name(
                        &key,
                        &CellName {
                            source: None,
                            cell,
                            metadata: NameMetadata::new(
                                c.store.name_owner(Some(&location))?,
                                NameProvenance::DefaultNamespace(location),
                            ),
                        },
                    )
                })
            }
            NameFact::NamespaceInclude {
                namespace,
                view,
                location,
            } => {
                let scope = crate::scope::FileScope {
                    imports: vec![view.clone()],
                };
                let cell = complete(CellFormula {
                    operation: Operation::Scope(scope),
                    inputs: vec![],
                })?;
                crate::context::with(|c| {
                    c.store.cell_put_name(
                        &Key::Include {
                            namespace: namespace.clone().into(),
                            view: cell,
                        },
                        &CellName {
                            source: None,
                            cell,
                            metadata: NameMetadata::new(
                                c.store.name_owner(Some(&location))?,
                                NameProvenance::Include(location.clone()),
                            ),
                        },
                    )
                })?;
                self.validate_family_at(&location, &namespace, None)
            }
            NameFact::NamespaceView {
                view,
                consumer,
                ordinal,
                location,
            } => self.validate_import_options(
                &consumer,
                format!("view {}:{}#{ordinal}", location.path, location.line),
                &view,
                &location,
            ),
        }
    }
    fn file_scope(&self, path: String, scope: crate::lua_boundary::ExecutedScope) -> Result<()> {
        let import_locations = scope
            .imports
            .iter()
            .map(|import| ImportLocation {
                namespace: import.view.namespace.clone(),
                definition: import.definition.clone(),
            })
            .collect::<Vec<_>>();
        let mut scope = crate::scope::FileScope {
            imports: scope
                .imports
                .into_iter()
                .map(|import| import.view)
                .collect(),
        };
        scope.canonicalize();
        let formula = cell_evaluator()?.select(
            &CellFormula {
                operation: Operation::Scope(scope.clone()),
                inputs: vec![],
            },
            |key| crate::context::with(|c| c.store.cell_selector_bindings(key)),
            |id| {
                crate::context::with(|c| {
                    Ok((
                        c.store.cell_formula(id)?.ok_or("missing scope input")?,
                        c.store.cell_result_required(id)?,
                    ))
                })
            },
        )?;
        let location = DeclarationLocation {
            path: path.clone(),
            line: 1,
        };
        let cell = complete_at(formula, &location, Vec::new(), "")?;
        crate::context::with(|c| {
            let key = Key::FileScope(c.store.canonical_file_path(&path));
            let origin = c.store.name_owner(Some(&location))?;
            let owner = &origin.declared_by;
            for old in c
                .store
                .cell_get_name(&key)?
                .into_iter()
                .filter(|old| old.metadata.owner() == owner)
            {
                c.store
                    .cell_retarget_candidate(&key, &owner, &old.cell, &cell)?;
            }
            c.store.cell_put_name(
                &key,
                &CellName {
                    source: None,
                    cell,
                    metadata: NameMetadata::new(
                        origin,
                        NameProvenance::Scope {
                            definition: location,
                            imports: import_locations,
                        },
                    ),
                },
            )
        })
    }
    fn namespace(&mut self, declaration: crate::lua_boundary::NamespaceDeclaration) -> Result<()> {
        let name = declaration.name;
        self.values
            .insert(declaration.reference, AddressValue::Namespace(name.clone()));
        if declaration.borrowed {
            return Ok(());
        }
        let location = declaration.location;
        let cell = complete_at(
            CellFormula {
                operation: Operation::Namespace(name.clone()),
                inputs: vec![],
            },
            &location,
            Vec::new(),
            &name,
        )?;
        crate::context::with(|c| {
            c.store.cell_put_name(
                &Key::Project(ProjectName::Namespace(name.clone())),
                &CellName {
                    source: None,
                    cell,
                    metadata: NameMetadata::new(
                        c.store.name_owner(Some(&location))?,
                        NameProvenance::Namespace(location.clone()),
                    ),
                },
            )
        })?;
        Ok(())
    }
    pub(crate) fn visible_types(
        &self,
        path: &str,
    ) -> Result<
        Vec<(
            String,
            crate::semantic_plan::Type,
            Option<DeclarationLocation>,
        )>,
    > {
        use crate::semantic_plan::values::StaticType;
        let scope = self
            .existing_scope_at(path)?
            .map(|(_, scope)| scope)
            .unwrap_or_default();
        let (names, _) = self.object_scope_names(&scope)?;
        let mut visible = BTreeMap::<String, std::collections::BTreeSet<CellId>>::new();
        let mut options = Vec::new();
        for (key, name) in names {
            if let Some(binding) = crate::context::with(|c| c.store.cell_get_name(&key))? {
                visible
                    .entry(name.clone())
                    .or_default()
                    .insert(binding.cell.clone());
                options.push((name.clone(), binding));
            }
        }
        let mut entries = Vec::new();
        for (name, binding) in options {
            if visible[&name].len() != 1 {
                continue;
            }
            let result = crate::context::with(|c| c.store.cell_result_required(&binding.cell))?;
            if let StaticType::Set(dtype) = result.r#type {
                entries.push((name, dtype, binding.metadata.definition().cloned()));
            }
        }
        Ok(entries)
    }
    pub(crate) fn namespace_names(
        &self,
        namespace: &str,
        views: Vec<crate::scope::View>,
    ) -> Result<Vec<String>> {
        let scope = crate::scope::FileScope {
            imports: vec![crate::scope::Import {
                namespace: namespace.into(),
                views,
            }],
        };
        let (names, _) = self.file_scope_names(&scope)?;
        Ok(names
            .into_iter()
            .map(|(_, name)| name)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect())
    }
    fn export(&mut self, declaration: crate::lua_boundary::ExportDeclaration) -> Result<()> {
        let reference = declaration.reference.clone();
        let location = declaration.location.clone();
        let name = declaration.name.clone().unwrap_or_default();
        let namespace = match self.values.get(&declaration.namespace) {
            Some(
                AddressValue::Namespace(name)
                | AddressValue::FieldDestination {
                    namespace: name, ..
                },
            ) => Some(name.clone()),
            _ => None,
        };
        match self.bind_export(declaration, &location) {
            Err(error) if !error.invalidates_command() => {
                let duplicate = matches!(&error, CoreError::Semantic(error) if error.kind == crate::error::SemanticErrorKind::DuplicateDeclaration);
                let previous = if let Some(namespace) = namespace.as_ref().filter(|_| duplicate) {
                    crate::context::with(|c| c.store.cell_get_name(&Key::object(namespace, &name)))?
                } else {
                    None
                };
                let related = previous
                    .into_iter()
                    .flat_map(|binding| binding.metadata.related(None))
                    .chain([location.clone().into()])
                    .collect();
                let cell = complete_at(
                    CellFormula {
                        operation: Operation::Error(error.to_string()),
                        inputs: vec![],
                    },
                    &location,
                    related,
                    &name,
                )?;
                // Readers of a failed publication get its cause, not a
                // missing export (architecture §3.8). A reserved namespace
                // admits no user key, not even a failed one.
                if let Some(namespace) = namespace.filter(|namespace| {
                    !duplicate
                        && super::formulas::identifier(&name)
                        && crate::storage::NameNamespace::check_publication(namespace).is_ok()
                }) {
                    let key = Key::object(&namespace, &name);
                    crate::context::with(|c| {
                        if c.store.cell_get_name(&key)?.is_some()
                            || c.store.saved_name_context().is_none()
                        {
                            return Ok(());
                        }
                        c.store.cell_put_name(
                            &key,
                            &CellName {
                                source: None,
                                cell,
                                metadata: NameMetadata::new(
                                    c.store.name_owner(Some(&location))?,
                                    NameProvenance::Export {
                                        kind: NameKind::Export,
                                        publication: Publication {
                                            definition: location.clone(),
                                            doc: PublicationDoc::Undocumented,
                                        },
                                    },
                                ),
                            },
                        )
                    })?;
                }
                self.values.insert(reference, AddressValue::Cell(cell));
                Ok(())
            }
            outcome => outcome,
        }
    }
    fn bind_export(
        &mut self,
        declaration: crate::lua_boundary::ExportDeclaration,
        location: &DeclarationLocation,
    ) -> Result<()> {
        use crate::lua_boundary::DimensionInput;
        use crate::storage::CellInput;

        let (namespace, fields_namespace) = match self.address_value(&declaration.namespace)? {
            AddressValue::Namespace(namespace) => (namespace.clone(), None),
            AddressValue::FieldDestination { namespace, fields } => {
                (namespace.clone(), Some(fields.as_str()))
            }
            AddressValue::Cell(cell) => {
                if let Some(message) = self.error_message(cell)? {
                    return Err(message.into());
                }
                return Err("unknown export namespace".into());
            }
            _ => return Err("unknown export namespace".into()),
        };
        crate::storage::NameNamespace::check_publication(&namespace)?;
        let name = declaration
            .name
            .as_deref()
            .filter(|name| {
                let mut chars = name.chars();
                chars
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                    && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
            })
            .ok_or("export name must be an identifier")?;
        if declaration.invalid {
            crate::context::with(|c| {
                c.store
                    .cell_check_export(&Key::object(&namespace, name), None)
            })?;
            return Err("namespace exports must be dimensions, metrics or functions".into());
        }
        if declaration.callable_without_source {
            return Err("model exports require a Lua function from a file".into());
        }
        let key = Key::object(&namespace, name);
        if let Some(previous) = crate::context::with(|c| c.store.cell_get_name(&key))? {
            // Another module's publication is ordered by the names table.
            let foreign = crate::context::with(|c| {
                c.store
                    .saved_name_context()
                    .is_some_and(|(module, _)| previous.metadata.owner() != module)
            });
            let failed = crate::context::with(|c| c.store.cell_failed_publication(&previous))?;
            let retiring = foreign
                || failed
                || crate::context::with(|c| {
                    c.store.saved_name_context().is_some_and(|(module, _)| {
                        previous.metadata.owner() == module
                            && c.store.cell_declaration_retiring(&module, &key)
                    })
                });
            let initial_declaration = declaration
                .base_reference
                .as_deref()
                .is_some_and(|reference| previous.metadata.declaration_ref() == Some(reference))
                || matches!(&declaration.value, Some(DimensionInput::Address(reference)) if previous.metadata.declaration_ref() == Some(reference.as_str()));
            if !retiring && (previous.metadata.is_exported() || !initial_declaration) {
                return Err(crate::error::SemanticError::new(
                    crate::error::SemanticErrorKind::DuplicateDeclaration,
                    format!("duplicate export {namespace}.{name}"),
                )
                .into());
            }
        }
        if let Some(table) = declaration.table {
            if fields_namespace.is_some() {
                return Err("with_fields_in requires a local result".into());
            }
            // A table is an object of its own kind next to dimensions
            // (reverse-sources.md «Таблица»).
            // A failed column is forwarded: its own diagnostic is the cause.
            let cell = self
                .publish_table(&namespace, name, table, location)?
                .unwrap_or_else(|failed| failed);
            return crate::context::with(|c| {
                c.store.cell_put_name(
                    &key,
                    &CellName {
                        source: None,
                        cell,
                        metadata: NameMetadata::new(
                            c.store.name_owner(Some(location))?,
                            NameProvenance::Export {
                                kind: NameKind::Export,
                                publication: Publication {
                                    definition: location.clone(),
                                    doc: PublicationDoc::Undocumented,
                                },
                            },
                        ),
                    },
                )
            });
        }
        if let Some(callable) = declaration.callable {
            if fields_namespace.is_some() {
                return Err("with_fields_in requires a local result".into());
            }
            crate::context::with(|c| {
                c.store
                    .define_namespace_callable(&callable.key, callable.code)
            })?;
            let cell = complete_at(
                CellFormula {
                    operation: Operation::CodeExport(callable.key.clone()),
                    inputs: vec![],
                },
                location,
                Vec::new(),
                name,
            )?;
            return crate::context::with(|c| {
                c.store.cell_put_name(
                    &key,
                    &CellName {
                        source: None,
                        cell,
                        metadata: NameMetadata::new(
                            c.store.name_owner(Some(location))?,
                            NameProvenance::Export {
                                kind: NameKind::Function,
                                publication: Publication {
                                    definition: location.clone(),
                                    doc: PublicationDoc::Undocumented,
                                },
                            },
                        ),
                    },
                )
            });
        }
        let value = declaration
            .value
            .ok_or("namespace object has no logical declaration")?;
        let input = self.returned_reference(value.clone())?;
        let local = self.local_dimension(self.syntax_cell(value)?, false)?;
        if declaration.qualified && local {
            return Err("cannot export a qualified local dimension".into());
        }
        let (mut cell, mut source) = match input {
            CellInput::Name(source) => {
                let binding = crate::context::with(|c| c.store.cell_get_name(&source))?
                    .ok_or("alias source is absent")?;
                // A nominal declaration may already bind its own key before the
                // export site is attached. Only true aliases follow another Name.
                let owner = (source != key).then_some(source);
                (binding.cell, owner)
            }
            CellInput::Cell(cell) => (cell, None),
        };
        if matches!(
            crate::context::with(|c| c.store.cell_result_required(&cell))?.r#type,
            crate::semantic_plan::values::StaticType::Metric(_)
        ) {
            return Err("publish metrics through Receiver.name".into());
        }
        if local && declaration.base_reference.is_none() {
            if let Some(message) = self.error_message(&cell)? {
                return Err(message.into());
            }
        }
        let mut fields = Vec::new();
        if local {
            let descriptor = crate::context::with(|c| c.store.cell_formula(&cell))?
                .ok_or("missing object declaration formula")?;
            if let Some((domain, prepared)) =
                cell_operation::prepared_descriptor(descriptor, |id| {
                    crate::context::with(|c| c.store.cell_formula(id))?
                        .ok_or_else(|| "missing prepared dimension formula".into())
                })?
            {
                cell = domain;
                source = None;
                fields = self.prepare_export_fields(
                    &cell,
                    prepared.iter().map(|(name, cell)| (name.as_str(), cell)),
                    fields_namespace,
                    location,
                )?;
            };
        } else if fields_namespace.is_some() {
            return Err("with_fields_in requires a local result".into());
        }
        crate::context::with(|c| {
            let origin = c.store.name_owner(Some(location))?;
            let publication = Publication {
                definition: location.clone(),
                doc: PublicationDoc::source(c.store.source_documentation(location)?),
            };
            let metadata = if let Some(previous) =
                c.store.cell_get_name(&key)?.filter(|candidate| {
                    candidate.cell == cell && candidate.metadata.owner() == origin.declared_by
                }) {
                let mut metadata = previous.metadata;
                metadata.attach_export(publication);
                metadata
            } else {
                NameMetadata::new(
                    origin.clone(),
                    NameProvenance::Export {
                        kind: NameKind::Export,
                        publication,
                    },
                )
            }
            .with_construction(declaration.construction);
            for (key, field) in &fields {
                c.store.cell_put_name(
                    &key.name_key(),
                    &CellName {
                        source: None,
                        cell: field.clone(),
                        metadata: NameMetadata::new(
                            origin.clone(),
                            NameProvenance::Declaration {
                                kind: NameKind::MetricDeclaration,
                                reference: declaration.reference.clone(),
                                exported_at: None,
                                publication: Publication {
                                    definition: location.clone(),
                                    doc: PublicationDoc::Undocumented,
                                },
                            },
                        ),
                    },
                )?;
            }
            c.store.cell_put_name(
                &key,
                &CellName {
                    source,
                    cell,
                    metadata,
                },
            )
        })?;
        for (key, _) in fields {
            self.validate_family_at(location, &key.namespace, Some(&key.name))?;
        }
        Ok(())
    }
}

impl Graph {
    /// Metric names listed by the options of the newest step of a view must name
    /// metrics visible after the earlier steps (§7.3). Each step is checked once
    /// at the call that creates it. The check subscribes to the namespace, so a
    /// later declaration repairs it.
    fn validate_import_options(
        &self,
        consumer: &str,
        validation: String,
        import: &crate::scope::Import,
        location: &DeclarationLocation,
    ) -> Result<()> {
        if import.views.last().is_none_or(|view| {
            view.only.as_ref().is_none_or(|only| only.is_empty())
                && view.hide.is_empty()
                && view.rename.is_empty()
        }) {
            return Ok(());
        }
        let formula = cell_evaluator()?.select(
            &CellFormula {
                operation: Operation::ImportOptions {
                    consumer: consumer.into(),
                    import: import.clone(),
                    unknown: Vec::new(),
                },
                inputs: vec![],
            },
            |key| crate::context::with(|c| c.store.cell_selector_bindings(key)),
            |id| {
                crate::context::with(|c| {
                    Ok((
                        c.store.cell_formula(id)?.ok_or("missing tq.use input")?,
                        c.store.cell_result_required(id)?,
                    ))
                })
            },
        )?;
        let cell = complete_at(formula, location, Vec::new(), consumer)?;
        crate::context::with(|c| {
            let module = c
                .store
                .saved_name_context()
                .map(|(module, _)| module)
                .unwrap_or_else(|| c.store.module_namespace(&location.path));
            c.store.cell_put_name(
                &Key::MetricValidation {
                    module,
                    namespace: import.namespace.clone(),
                    name: Some(validation),
                },
                &CellName {
                    source: None,
                    cell,
                    metadata: NameMetadata::new(
                        c.store.name_owner(Some(location))?,
                        NameProvenance::MetricValidation(location.clone()),
                    ),
                },
            )
        })
    }
}
