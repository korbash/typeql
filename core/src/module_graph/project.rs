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
        let formula = select_declaration(&recipe)?.formula;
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
        let operands = self.read_operands(&fact);
        self.install_fact(fact)?;
        if let Some((output, inputs)) = operands {
            self.trace_operands(&output, inputs)?;
        }
        Ok(())
    }
    fn install_fact(&mut self, fact: crate::lua_boundary::NameFact) -> Result<()> {
        use crate::lua_boundary::NameFact;
        match fact {
            NameFact::OtherRead { path, field } => self.other_read(path, field),
            NameFact::Dimension(declaration) => self.dimension(declaration),
            NameFact::Binary(binary) => self.binary(binary),
            NameFact::Unary(unary) => self.unary(unary),
            NameFact::Member(member) => self.member(member),
            NameFact::UnusedRead { input, location } => {
                self.keep_local_check(self.syntax_cell(input)?, &location)
            }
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
                            let message = if first.is_some() {
                                "tq.set_default_namespace is called once per file".into()
                            } else {
                                error.to_string()
                            };
                            complete_at_subject(
                                CellFormula {
                                    operation: Operation::Error(message),
                                    inputs: vec![],
                                },
                                &location,
                                first
                                    .into_iter()
                                    .flat_map(|first| first.metadata.related(None))
                                    .collect(),
                                crate::storage::DiagnosticSubject::Name(key),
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
            } => self.validate_import_options(&consumer, ordinal, &view, &location),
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
        let formula = select_declaration(&CellFormula {
            operation: Operation::Scope(scope.clone()),
            inputs: vec![],
        })?
        .formula;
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
            c.store.cell_put_shared_name(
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
    fn export(&mut self, declaration: crate::lua_boundary::ExportDeclaration) -> Result<()> {
        let reference = declaration.reference.clone();
        let location = declaration.location.clone();
        let anchor = declaration.anchor;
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
                                            anchor: anchor.into(),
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
            AddressValue::Cell(cell) | AddressValue::Traced { cell, .. } => {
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
                    format!(
                        "duplicate export {}.{name}",
                        crate::storage::NameNamespace::from(namespace.as_str()).diagnostic()
                    ),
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
            let cell = self.publish_table(&namespace, name, table, location)?;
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
                                    anchor: declaration.anchor.into(),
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
                                    anchor: declaration.anchor.into(),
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
        let (mut cell, mut source, unresolved, local) = match input {
            CellInput::Name(source) => {
                let binding = crate::context::with(|c| c.store.cell_get_name(&source))?;
                // An explicit object name denotes a published receiver. The
                // alias subscribes to that Name directly, so it needs no
                // temporary NamedValue cell to discover its locality.
                let (cell, local) = match (&binding, &value) {
                    (Some(binding), DimensionInput::Name { key: Key::Object { .. } }) => {
                        (binding.cell, false)
                    }
                    _ => {
                        // An unresolved name needs a diagnostic cell. Local
                        // addresses can still carry fields for publication.
                        let syntax = self.syntax_cell(value)?;
                        (binding.as_ref().map_or(syntax, |binding| binding.cell),
                         self.local_dimension(syntax, false)?)
                    }
                };
                let owner = (source != key).then_some(source);
                (cell, owner, binding.is_none(), local)
            }
            CellInput::Cell(cell) => (cell, None, false, self.local_dimension(cell, false)?),
        };
        if declaration.qualified && local {
            return Err("cannot export a qualified local dimension".into());
        }
        if matches!(
            crate::context::with(|c| c.store.require_result(&cell))?.r#type,
            crate::semantic_plan::values::StaticType::Metric(_)
        ) {
            return Err("publish metrics through Receiver.name".into());
        }
        let mut fields = Vec::new();
        let mut batch_roles = Vec::new();
        let mut export_kind = NameKind::Export;
        if local {
            let descriptor = crate::context::with(|c| c.store.formula(&cell))?
                .ok_or("missing object declaration formula")?;
            if let Some((domain, mut prepared)) =
                cell_operation::prepared_descriptor(descriptor, |id| {
                    crate::context::with(|c| c.store.formula(id))?
                        .ok_or_else(|| "missing prepared dimension formula".into())
                })?
            {
                cell = domain;
                source = None;
                // A formula prepared by the author reports its error on its
                // own line. A field taken from the branches of a union or a
                // generated projection has no line: the publication is where
                // its error is reported.
                let mut reported = BTreeSet::new();
                for (name, field) in &prepared {
                    let own = crate::context::with(|c| c.store.cell_users(field))?
                        .into_iter()
                        .any(|user| matches!(user, crate::storage::CellUser::Name { key: Key::Diagnostic { .. }, .. }));
                    if own {
                        reported.insert(name.clone());
                    }
                }
                let constructor = crate::context::with(|c| c.store.formula(&cell))?
                    .ok_or("missing prepared domain formula")?
                    .operation;
                if matches!(
                    constructor,
                    Operation::OneOf | Operation::History | Operation::FamilyHistory(_) | Operation::KnownKeys | Operation::Current | Operation::Image
                ) {
                    let mut explicit = Vec::new();
                    for (name, field) in &prepared {
                        if !matches!(
                            crate::context::with(|c| c.store.formula(field))?.map(|f| f.operation),
                            Some(Operation::HistoryProjection(_))
                        ) {
                            explicit.push(name.clone());
                        }
                    }
                    let destination = match fields_namespace {
                        Some(fields) => Some(fields.to_owned()),
                        None => match self.default_metric_namespace(&location.path) {
                            Ok(fields) => Some(fields),
                            Err(error)
                                if matches!(
                                    constructor,
                                    Operation::Image | Operation::OneOf | Operation::History | Operation::FamilyHistory(_)
                                ) && explicit.is_empty()
                                    && !error.invalidates_command() =>
                            {
                                // The object itself must reject late implicit
                                // fields. A disconnected check would still
                                // expose a successful object to its readers.
                                prepared.clear();
                                cell = complete(CellFormula {
                                    operation: Operation::CheckFieldDestination { explicit: None },
                                    inputs: vec![CellInput::Cell(cell)],
                                })?;
                                self.keep_local_check(cell, location)?;
                                None
                            }
                            Err(error) => return Err(error),
                        },
                    };
                    if !explicit.is_empty()
                        && (!matches!(constructor, Operation::Image)
                            || explicit.iter().any(|name| name == "id"))
                    {
                        cell = complete(CellFormula {
                            operation: Operation::CheckFieldDestination {
                                explicit: Some(explicit.clone()),
                            },
                            inputs: vec![CellInput::Cell(cell)],
                        })?;
                        self.keep_local_check(cell, location)?;
                        for (_, field) in &mut prepared {
                            let Some(mut projection) =
                                crate::context::with(|c| c.store.formula(field))?
                            else {
                                continue;
                            };
                            if matches!(
                                projection.operation,
                                Operation::PreparedProjection(_) | Operation::Formula { .. }
                            ) {
                                projection.inputs[0] = CellInput::Cell(cell);
                                *field = complete(projection)?;
                            }
                        }
                    }
                    if let Some(fields) = destination {
                        export_kind = NameKind::PreparedExport(fields);
                    }
                }
                fields = self.prepare_export_fields(
                    &cell,
                    prepared.iter().map(|(name, cell)| (name.as_str(), cell)),
                    &reported,
                    fields_namespace,
                    location,
                )?;
                if matches!(constructor, Operation::History | Operation::FamilyHistory(_)) && self.error_message(&cell)?.is_none()
                {
                    batch_roles = self.prepare_batch_fields(cell, fields_namespace, location)?;
                }
            };
        } else if fields_namespace.is_some() {
            return Err("with_fields_in requires a local result".into());
        }
        crate::context::with(|c| {
            let origin = c.store.name_owner(Some(location))?;
            let publication = Publication {
                anchor: declaration.anchor.into(),
                definition: location.clone(),
                doc: PublicationDoc::source(
                    c.store.source_documentation(location, declaration.anchor)?,
                ),
            };
            let metadata = if let Some(previous) = c
                .store
                .cell_own_candidate(&key, &origin.declared_by)?
                .filter(|candidate| candidate.cell == cell)
            {
                let mut metadata = previous.metadata;
                metadata.attach_export(publication);
                metadata
            } else {
                NameMetadata::new(
                    origin.clone(),
                    NameProvenance::Export {
                        kind: export_kind,
                        publication,
                    },
                )
            }
            .with_construction(declaration.construction);
            for (batch, (key, field)) in fields
                .iter()
                .map(|f| (false, f))
                .chain(batch_roles.iter().map(|f| (true, f)))
            {
                let name = CellName {
                    source: None,
                    cell: field.clone(),
                    metadata: NameMetadata::new(
                        origin.clone(),
                        NameProvenance::Declaration {
                            kind: NameKind::MetricDeclaration,
                            reference: declaration.reference.clone(),
                            exported_at: None,
                            publication: Publication {
                                anchor: declaration.anchor.into(),
                                definition: location.clone(),
                                doc: PublicationDoc::Undocumented,
                            },
                        },
                    ),
                };
                if batch {
                    c.store.put_batch_role(&key.name_key(), &name)?;
                } else {
                    c.store.cell_put_name(&key.name_key(), &name)?;
                }
            }
            c.store.cell_put_name(
                &key,
                &CellName {
                    source,
                    cell,
                    metadata: metadata.clone(),
                },
            )?;
            if unresolved {
                c.store.cell_publish_error(
                    &cell,
                    &metadata,
                    crate::storage::DiagnosticSubject::Name(key.clone()),
                )?;
            }
            Ok::<(), CoreError>(())
        })?;
        for (key, _) in fields.into_iter().chain(batch_roles) {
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
        occurrence: u64,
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
        let formula = select_declaration(&CellFormula {
            operation: Operation::ImportOptions {
                consumer: consumer.into(),
                import: import.clone(),
                unknown: Vec::new(),
            },
            inputs: vec![],
        })?
        .formula;
        let cell = complete_at(formula, location, Vec::new(), consumer)?;
        crate::context::with(|c| {
            let owner = c.store.name_owner(Some(location))?;
            c.store.cell_put_name(
                &Key::ViewValidation {
                    module: owner.declared_by.clone(),
                    call: c.store.current_call_key(),
                    occurrence,
                },
                &CellName {
                    source: None,
                    cell,
                    metadata: NameMetadata::new(
                        owner,
                        NameProvenance::MetricValidation(location.clone()),
                    ),
                },
            )
        })
    }
}
