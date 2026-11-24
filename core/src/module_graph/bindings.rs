//! Lua records become typed physical contracts, separately from logical cells.
use super::*;
use crate::lua_boundary::{
    DimensionInput, DisplayScope, ExpressionSite, NamedSource, PhysicalInput, TableBinding,
};
use crate::storage::{
    bindings::*, CellInput, CellNameKey, CellUser, DiagnosticSubject, NameNamespace, ProjectName,
};

fn binding_key(value: &impl serde::Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(crate::storage::canonical_key(value)?)
    ))
}
impl Graph {
    pub(in crate::module_graph) fn forward_physical_failure(
        &mut self,
        site: &ExpressionSite,
        input: &PhysicalInput,
    ) -> Result<bool> {
        if let PhysicalInput::Address(address) = input {
            if let AddressValue::Cell(cell) = self.address_value(address)? {
                if self.error_message(cell)?.is_some() {
                    self.values
                        .insert(site.reference.clone(), AddressValue::Cell(*cell));
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub(crate) fn physical_binding_key(
        &self,
        reference: crate::lua_boundary::PhysicalInput,
    ) -> Result<String> {
        match reference {
            PhysicalInput::Key { key } => Ok(key),
            PhysicalInput::Address(address) => match self.address_value(&address)? {
                AddressValue::Physical(key) => Ok(key.clone()),
                AddressValue::Cell(cell) => Err(self.error_message(cell)?.unwrap_or_else(|| "from source must be an explicitly selected materialized handle or finite catalog".into()).into()),
                _ => Err("from source must be an explicitly selected materialized handle or finite catalog".into()),
            },
        }
    }
    fn physical_selection(
        &self,
        domain: &CellId,
        scope: &DisplayScope,
    ) -> Result<(CellId, crate::scope::FileScope)> {
        let (scope_cell, context) = self.file_scope_value_for(scope, None)?;
        let file_scope = Self::selection_scope_key_for(scope, None);
        let formula = CellFormula {
            operation: Operation::Interface(cell_operation::Interface::new(
                cell_operation::AccessScope {
                    key: file_scope.clone(),
                    qualified: scope.namespace.is_some() || scope.source.is_some(),
                },
            )),
            inputs: vec![
                CellInput::Cell(domain.clone()),
                CellInput::Cell(scope_cell),
                CellInput::Name(file_scope.clone()),
            ],
        };
        let selected = cell_evaluator()?.select_decision(
            &formula,
            |key| crate::context::with(|c| c.store.cell_selector_bindings(key)),
            |cell| {
                crate::context::with(|c| {
                    Ok((
                        c.store
                            .cell_formula(cell)?
                            .ok_or("missing physical selection input")?,
                        c.store.cell_result_required(cell)?,
                    ))
                })
            },
        )?;
        if let Some(entries) = selected.response.entries() {
            if let Some((name, _)) = entries.iter().find(|(_, entry)| entry.best.len() > 1) {
                return Err(format!("ambiguous metric {name} in physical contract").into());
            }
        }
        Ok((complete(selected.formula)?, context))
    }
    fn physical_publish(
        &self,
        key: &str,
        root: CellId,
        contract: Contract,
        origin: NameOwner,
        definition: Option<crate::lua_boundary::DeclarationLocation>,
    ) -> Result<()> {
        crate::context::with(|c| {
            c.store.cell_check_export(
                &CellNameKey::Project(ProjectName::Binding(key.into())),
                None,
            )?;
            c.store
                .stage_physical_binding(key, root, contract, origin, definition)
        })
    }
    fn representation(&self, selection: CellId, table: bool) -> Result<CellId> {
        complete(CellFormula {
            operation: Operation::ImplementationRepresentation { table },
            inputs: vec![CellInput::Cell(selection)],
        })
    }
    pub(super) fn binding_source(
        &mut self,
        site: &ExpressionSite,
        input: DimensionInput,
        storage: TableBinding,
        scope: &DisplayScope,
    ) -> Result<()> {
        self.saved_cell_wave()?;
        let domain = self.syntax_cell(input)?;
        self.require_binding_dimension(&domain, "materialized_as expects a dimension")?;
        let (selection, scope) = self.physical_selection(&domain, scope)?;
        let TableBinding { database, table } = storage;
        let origin = crate::context::with(|c| c.store.name_owner(site.location.as_ref()))?;
        let key = binding_key(&(
            "representation",
            &origin.declared_by,
            &domain,
            &scope,
            &database,
            &table,
        ))?;
        let members = crate::context::with(|c| columns(&c.store, &selection))?;
        let root = self.representation(selection, true)?;
        let fields = self.prepare_binding_columns(&key, domain, selection, &members)?;
        let (domain_ref, selection_ref) = crate::context::with(|c| {
            Ok::<_, CoreError>((
                c.store
                    .physical_input(&key, "domain", domain.clone(), origin.clone())?,
                c.store
                    .physical_input(&key, "selection", selection, origin.clone())?,
            ))
        })?;
        self.physical_publish(
            &key,
            root,
            Contract::Representation(Representation {
                domain: domain_ref,
                selection: selection_ref,
                scope,
                storage: Storage::Table { database, table },
            }),
            origin.clone(),
            site.location.clone(),
        )?;
        self.publish_binding_columns(fields, origin)?;
        self.values
            .insert(site.reference.clone(), AddressValue::Physical(key));
        Ok(())
    }
    pub(super) fn binding_catalog(
        &mut self,
        site: &ExpressionSite,
        input: DimensionInput,
        rows: Vec<BTreeMap<String, crate::datum::Datum>>,
        label: Option<String>,
        scope: &DisplayScope,
    ) -> Result<()> {
        let domain = self.syntax_cell(input)?;
        self.require_binding_dimension(&domain, "catalog requires a dimension schema")?;
        let (selection, scope) = self.physical_selection(&domain, scope)?;
        let members = crate::context::with(|c| columns(&c.store, &selection))?;
        let origin = crate::context::with(|c| c.store.name_owner(site.location.as_ref()))?;
        // Row literals are physical data. They never participate in cell identity.
        let key = binding_key(&("catalog", &origin.declared_by, &domain, &scope, &label))?;
        let root = self.representation(selection, false)?;
        let fields = self.prepare_binding_columns(&key, domain, selection, &members)?;
        let mut types = BTreeMap::new();
        for (name, cell) in &members {
            let result = crate::context::with(|c| c.store.cell_result_required(cell))?;
            let crate::semantic_plan::values::StaticType::Metric(dtype) = result.r#type else {
                return Err("catalog columns must be metrics".into());
            };
            types.insert(name.clone(), dtype.result);
        }
        for row in &rows {
            for name in row.keys() {
                if !types.contains_key(name) {
                    return Err(format!(
                        "catalog column {name} is absent from the selected schema view"
                    )
                    .into());
                }
            }
            for (name, dtype) in &types {
                let value = row.get(name).cloned().unwrap_or_default();
                let accepts = self.with_builtin_types(|builtins| {
                    crate::membership::accepts(dtype, &value, builtins)
                })?;
                if !accepts {
                    return Err(format!("catalog value does not belong to column {name}").into());
                }
            }
        }
        let (domain_ref, selection_ref) = crate::context::with(|c| {
            Ok::<_, CoreError>((
                c.store
                    .physical_input(&key, "domain", domain.clone(), origin.clone())?,
                c.store
                    .physical_input(&key, "selection", selection, origin.clone())?,
            ))
        })?;
        self.physical_publish(
            &key,
            root,
            Contract::Representation(Representation {
                domain: domain_ref,
                selection: selection_ref,
                scope,
                storage: Storage::Finite { rows },
            }),
            origin.clone(),
            site.location.clone(),
        )?;
        self.publish_binding_columns(fields, origin)?;
        self.values
            .insert(site.reference.clone(), AddressValue::Physical(key));
        Ok(())
    }
    fn prepare_binding_columns(
        &self,
        key: &str,
        domain: CellId,
        selection: CellId,
        columns: &[(String, CellId)],
    ) -> Result<Vec<(CellNameKey, CellId)>> {
        if let Some(error) = self.error_message(&domain)? {
            return Err(error.into());
        }
        let read = complete(CellFormula {
            operation: Operation::ImplementationRead(key.to_owned()),
            inputs: vec![CellInput::Cell(domain)],
        })?;
        if let Some(error) = self.error_message(&read)? {
            return Err(error.into());
        }
        let namespace = NameNamespace::Columns {
            binding: key.into(),
        };
        columns
            .iter()
            .map(|(name, _)| {
                let field = complete(CellFormula {
                    operation: Operation::ImplementationColumn(name.clone()),
                    inputs: vec![CellInput::Cell(read), CellInput::Cell(selection)],
                })?;
                Ok((CellNameKey::metric(namespace.clone(), name, read), field))
            })
            .collect()
    }

    fn publish_binding_columns(
        &self,
        columns: Vec<(CellNameKey, CellId)>,
        origin: NameOwner,
    ) -> Result<()> {
        for (key, field) in columns {
            crate::context::with(|c| {
                c.store.cell_put_name(
                    &key,
                    &CellName {
                        source: None,
                        cell: field,
                        metadata: NameMetadata::new(
                            origin.clone(),
                            NameProvenance::ImplementationColumn,
                        ),
                    },
                )
            })?;
        }
        Ok(())
    }
    pub(super) fn binding_read(
        &mut self,
        site: &ExpressionSite,
        input: PhysicalInput,
    ) -> Result<()> {
        if self.forward_physical_failure(site, &input)? {
            return Ok(());
        }
        let key = self.physical_binding_key(input)?;
        let binding = crate::context::with(|c| c.store.checked_physical_binding(&key))?
            .ok_or("selected physical source no longer exists")?;
        let Contract::Representation(source) = binding.contract else {
            return Err("from read requires a representation handle".into());
        };
        self.complete_expression(
            site,
            "binding_read",
            CellFormula {
                operation: Operation::ImplementationRead(key.clone()),
                inputs: vec![CellInput::Cell(crate::context::with(|c| {
                    source.domain.cell(&c.store)
                })?)],
            },
        )
    }
    pub(super) fn binding_from(
        &mut self,
        site: &ExpressionSite,
        target: DimensionInput,
        target_scope: &DisplayScope,
        decoded: Option<DimensionInput>,
        decoded_scope: &DisplayScope,
        sources: Vec<NamedSource>,
        identity: String,
    ) -> Result<()> {
        let target = self.syntax_cell(target)?;
        self.require_binding_dimension(&target, "from target must be a dimension")?;
        if target_scope.namespace.is_none() {
            return Err("from requires an explicit target namespace/view".into());
        }
        let mut bindings = BTreeMap::new();
        let mut failed_source = false;
        for source in sources {
            let name = source
                .name
                .filter(|name| !name.is_empty())
                .ok_or("from sources require nonempty string names")?;
            let value = source.value.ok_or_else(|| {
                format!("from source {name} must be an explicitly selected source handle or finite catalog")
            })?;
            if self.forward_physical_failure(site, &value)? {
                failed_source = true;
            } else {
                bindings.insert(name, self.physical_binding_key(value)?);
            }
        }
        if failed_source {
            let Some(AddressValue::Cell(failure)) = self.values.get(&site.reference).cloned()
            else {
                return Err(CoreError::Internal(
                    "failed from source was not forwarded".into(),
                ));
            };
            return self.declare_failed_recovery(site, target, failure);
        }
        if bindings.is_empty() {
            return Err("from requires at least one explicitly selected source".into());
        }
        let builder_message =
            "from builder must return a dimension qualified with its decoded namespace/view";
        let decoded = self.syntax_cell(decoded.ok_or(builder_message)?)?;
        self.require_binding_dimension(&decoded, builder_message)?;
        if decoded_scope.namespace.is_none() && decoded_scope.source.is_none() {
            return Err(builder_message.into());
        }
        let (target_selection, target_view) = self.physical_selection(&target, target_scope)?;
        let (decoded_selection, decoded_view) = self.physical_selection(&decoded, decoded_scope)?;
        let origin = crate::context::with(|c| c.store.name_owner(site.location.as_ref()))?;
        let key = binding_key(&(
            "recovery",
            &origin.declared_by,
            &target,
            &target_view,
            &bindings,
        ))?;
        let declaration = Recovery {
            target: BindingCell::named(&key, "target"),
            target_selection: BindingCell::named(&key, "target_selection"),
            target_view,
            identity,
            decoded: BindingCell::named(&key, "decoded"),
            decoded_selection: BindingCell::named(&key, "decoded_selection"),
            decoded_view,
            sources: bindings,
        };
        let name = declaration.name(&key);
        let store = &crate::context::current().store;
        store.cell_check_export(&name, None)?;
        let slots = [
            (&declaration.target, target),
            (&declaration.target_selection, target_selection),
            (&declaration.decoded, decoded),
            (&declaration.decoded_selection, decoded_selection),
        ];
        let mut inputs = Vec::new();
        for (slot, cell) in slots {
            store.cell_put_name(
                &slot.0,
                &CellName {
                    source: None,
                    cell,
                    metadata: NameMetadata::new(
                        origin.clone(),
                        NameProvenance::ImplementationInput,
                    ),
                },
            )?;
            inputs.push(CellInput::Cell(cell));
        }
        let sources = declaration.sources.values().collect::<BTreeSet<_>>();
        for source in sources {
            inputs.push(CellInput::Name(CellNameKey::Project(ProjectName::Binding(
                source.clone(),
            ))));
            inputs.push(CellInput::Name(Recovery::source_name(source)));
        }
        let operation = Operation::ImplementationRecovery {
            binding: key.clone(),
            recovery: Box::new(declaration),
        };
        let previous = store.cell_get_name(&name)?;
        if let Some(root) = &previous {
            if let Some(formula) = store.cell_formula(&root.cell)? {
                if formula.operation == operation && formula.inputs.starts_with(&inputs) {
                    // Keep the validated lookup dependencies through re-execution.
                    // Changes to those names will still wake the ordinary users.
                    inputs = formula.inputs;
                }
            }
        }
        let cell = complete(CellFormula { operation, inputs })?;
        store.cell_put_name(
            &name,
            &CellName {
                source: None,
                cell,
                metadata: NameMetadata::new(
                    origin,
                    NameProvenance::RecoveryDeclaration(site.location.clone()),
                ),
            },
        )?;
        if previous.is_some_and(|root| root.cell == cell) {
            let binding = CellNameKey::Project(ProjectName::Binding(key));
            if let Some(candidate) = store.cell_get_name(&binding)? {
                // Reclaim this unchanged publication from the retiring module.
                store.cell_put_name(&binding, &candidate)?;
                return Ok(());
            }
        }
        self.affected_recoveries.insert(name);
        Ok(())
    }

    /// A recovery over a failed source is still declared for its target. Its
    /// value is the source's Error, so readers of the target get that cause
    /// instead of a missing implementation. The source reports the cause.
    fn declare_failed_recovery(
        &mut self,
        site: &ExpressionSite,
        target: CellId,
        failure: CellId,
    ) -> Result<()> {
        let cause = self
            .error_message(&failure)?
            .ok_or("failed from source has no error")?;
        let origin = crate::context::with(|c| c.store.name_owner(site.location.as_ref()))?;
        let key = binding_key(&(
            "failed_recovery",
            &origin.declared_by,
            &target,
            &site.reference,
        ))?;
        let cell = complete(CellFormula {
            operation: Operation::Error(cause),
            inputs: vec![CellInput::Cell(target), CellInput::Cell(failure)],
        })?;
        crate::context::with(|c| {
            let name = CellNameKey::Project(ProjectName::Binding(key));
            c.store.cell_check_export(&name, None)?;
            c.store.cell_put_name(
                &name,
                &CellName {
                    source: None,
                    cell,
                    metadata: NameMetadata::new(
                        origin,
                        NameProvenance::PhysicalBinding {
                            kind: crate::storage::bindings::BindingKind::Recovery,
                            definition: site.location.clone(),
                        },
                    ),
                },
            )
        })
    }

    fn require_binding_dimension(&self, cell: &CellId, message: &str) -> Result<()> {
        let result = crate::context::with(|c| c.store.cell_result_required(cell))?;
        if let crate::semantic_plan::values::Value::Error(error) = result.value {
            return Err(error.into());
        }
        if matches!(
            result.r#type,
            crate::semantic_plan::values::StaticType::Set(_)
        ) {
            return Ok(());
        }
        Err(message.into())
    }

    pub(crate) fn publish_recoveries(&mut self) -> Result<()> {
        let mut pending = std::mem::take(&mut self.affected_recoveries);
        if pending.is_empty() {
            return Ok(());
        }
        let store = &crate::context::current().store;
        let mut declarations = BTreeMap::new();
        while let Some(name) = pending.pop_first() {
            let CellNameKey::Project(ProjectName::Recovery { source, binding }) = &name else {
                unreachable!("only recovery declarations can be scheduled");
            };
            if declarations.contains_key(binding) {
                continue;
            }
            let Some(root) = store.cell_get_name(&name)? else {
                continue;
            };
            let recovery = store.recovery_recipe(&root.cell)?;
            declarations.insert(binding.clone(), (name.clone(), root, recovery));
            // A changed validity can affect anyone who has selected the
            // source, even if its candidate declaration still looks the same.
            for user in store.name_users(&Recovery::source_name(source))? {
                if let CellUser::Cell(cell) = user {
                    let formula = store.cell_formula(&cell)?.ok_or("missing recovery user")?;
                    if let Operation::ImplementationRecovery { binding, recovery } =
                        formula.operation
                    {
                        pending.insert(recovery.name(&binding));
                    }
                }
            }
        }

        let mut candidates = declarations.keys().cloned().collect::<BTreeSet<_>>();
        let mut rejected = BTreeMap::new();
        // Reject invalid inputs and decoder formulas independently of lookup
        // selection, before they can make another recovery ambiguous.
        for (key, (_, _, recovery)) in &declarations {
            if let Err(error) = store.physical_validate_decoder_inputs(recovery) {
                candidates.remove(key);
                rejected.insert(key.clone(), error);
            }
        }
        let mut column_failures = BTreeMap::new();
        for key in &candidates {
            if let Err(error) = store.physical_validate_columns(&declarations[key].2) {
                column_failures.insert(key.clone(), error);
            }
        }
        candidates.retain(|key| !column_failures.contains_key(key));
        let dependencies = loop {
            let available = |key: &str| {
                if declarations.contains_key(key) {
                    Ok(candidates.contains(key))
                } else {
                    store.physical_is_declared(key)
                }
            };
            let mut failures = BTreeMap::new();
            let mut dependencies = BTreeMap::new();
            for key in &candidates {
                match store.physical_validate_decoder(key, &declarations[key].2, available) {
                    Ok(check) if check.ambiguities.is_empty() => {
                        dependencies.insert(key.clone(), check.dependencies);
                    }
                    Ok(check) => {
                        failures.insert(key.clone(), check.ambiguities);
                    }
                    Err(error) if error.invalidates_command() => return Err(error),
                    Err(error) => {
                        failures.insert(key.clone(), vec![error]);
                    }
                }
            }
            if failures.is_empty() {
                break dependencies;
            }
            // Missing or cyclic lookup dependencies may eliminate an apparent
            // ambiguity. Even when all failures are ambiguous, exclude those
            // whose ambiguity relies on valid candidates before their users.
            let hard_failure = failures
                .values()
                .flatten()
                .any(|error| inverse_ambiguity(error).is_none());
            let mut rejected_now = BTreeMap::new();
            for (key, errors) in &failures {
                let cause = errors.iter().find(|error| match inverse_ambiguity(error) {
                    None => true,
                    Some((binding, ambiguous)) => {
                        !hard_failure
                            && binding == key
                            && ambiguous
                                .iter()
                                .filter(|candidate| {
                                    *candidate == key || !failures.contains_key(*candidate)
                                })
                                .count()
                                >= 2
                    }
                });
                if let Some(cause) = cause {
                    rejected_now.insert(key.clone(), cause.clone());
                }
            }
            // Mutually ambiguous selections have no unique provider.
            if rejected_now.is_empty() {
                rejected_now.extend(failures.into_iter().map(|(key, errors)| {
                    (
                        key,
                        errors
                            .into_iter()
                            .next()
                            .expect("at least one lookup failure"),
                    )
                }));
            }
            for (key, error) in rejected_now {
                candidates.remove(&key);
                rejected.insert(key, error);
            }
        };
        for (key, column_error) in column_failures {
            let available = |key: &str| {
                if declarations.contains_key(key) {
                    Ok(candidates.contains(key))
                } else {
                    store.physical_is_declared(key)
                }
            };
            let error =
                match store.physical_validate_decoder(&key, &declarations[&key].2, available) {
                    Ok(check) => check.ambiguities.into_iter().next().unwrap_or(column_error),
                    Err(error) if error.invalidates_command() => return Err(error),
                    Err(error) => error,
                };
            rejected.insert(key, error);
        }
        for (key, (name, mut root, recovery)) in declarations {
            let binding = CellNameKey::Project(ProjectName::Binding(key.clone()));
            let diagnostic = CellNameKey::Diagnostic {
                module: root.metadata.owner().to_owned(),
                name: format!("binding_from:{key}"),
            };
            let selected = dependencies.get(&key).into_iter().flatten();
            save_recovery_dependencies(store, &name, &mut root, &recovery, selected)?;
            if let Some(error) = rejected.remove(&key) {
                store.cell_delete_name(&binding)?;
                reject_recovery(store, name, root.metadata, &diagnostic, error)?;
            } else {
                store.cell_delete_name(&diagnostic)?;
                if !store.physical_is_published(&key)? {
                    self.physical_publish(
                        &key,
                        recovery.target.cell(store)?,
                        Contract::Recovery(recovery),
                        root.metadata.owner_origin(),
                        None,
                    )?;
                }
            }
        }
        Ok(())
    }
}

fn save_recovery_dependencies<'a>(
    store: &crate::storage::Store,
    name: &CellNameKey,
    root: &mut CellName,
    recovery: &Recovery,
    selected: impl Iterator<Item = &'a String>,
) -> Result<()> {
    let mut formula = store
        .cell_formula(&root.cell)?
        .ok_or("missing recovery dependency formula")?;
    formula.inputs.retain(|input| match input {
        CellInput::Name(CellNameKey::Project(ProjectName::Binding(key))) => {
            recovery.sources.values().any(|source| source == key)
        }
        _ => true,
    });
    formula.inputs.extend(selected.map(|binding| {
        CellInput::Name(CellNameKey::Project(ProjectName::Binding(binding.clone())))
    }));
    let cell = complete(formula)?;
    if cell != root.cell {
        root.cell = cell;
        store.cell_put_name(name, root)?;
    }
    Ok(())
}

fn reject_recovery(
    store: &crate::storage::Store,
    name: CellNameKey,
    metadata: NameMetadata,
    diagnostic: &CellNameKey,
    error: CoreError,
) -> Result<()> {
    if error.invalidates_command() {
        return Err(error);
    }
    if let Some(location) = metadata.definition() {
        let cell = complete(CellFormula {
            operation: Operation::Error(error.to_string()),
            inputs: vec![],
        })?;
        store.cell_put_name(
            diagnostic,
            &CellName {
                source: None,
                cell,
                metadata: NameMetadata::diagnostic_name(
                    metadata.owner_origin(),
                    DiagnosticSite::from(location.clone()),
                    DiagnosticSubject::Name(name),
                ),
            },
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_recovery_is_a_user_of_the_exact_binding_name() {
        let mut engine = crate::Engine::memory().unwrap();
        engine.command(crate::Transaction::Begin).unwrap();
        engine.saved_names_begin("model").unwrap();
        super::super::identity_tests::append_fixture(
            &engine,
            super::super::identity_tests::proven_fixture(json!({"records":[
                {"kind":"dimension","ref":"@typeql:d","name":"Row","arguments":0}
            ]})),
        )
        .unwrap();
        engine
            .with(|| {
                crate::context::with(|context| {
                    let named = DisplayScope {
                        namespace: Some("fixture".into()),
                        ..Default::default()
                    };
                    let site = ExpressionSite {
                        reference: "@typeql:from".into(),
                        location: Some(DeclarationLocation {
                            path: "/model.lua".into(),
                            line: 3,
                        }),
                    };
                    let dimension = || DimensionInput::Address("@typeql:d".into());
                    let mut graph = context.module_graph.borrow_mut();
                    graph.binding_from(
                        &site,
                        dimension(),
                        &named,
                        Some(dimension()),
                        &named,
                        vec![NamedSource {
                            name: Some("rows".into()),
                            value: Some(PhysicalInput::Key {
                                key: "source".into(),
                            }),
                        }],
                        "id".into(),
                    )?;
                    let store = &context.store;
                    let name = graph.affected_recoveries.first().expect("recovery").clone();
                    let mut root = store.cell_get_name(&name)?.expect("recovery root");
                    let recovery = store.recovery_recipe(&root.cell)?;
                    let key = "selected".to_owned();
                    let binding = CellNameKey::Project(ProjectName::Binding(key.clone()));
                    let family = Recovery::source_name("source");
                    save_recovery_dependencies(
                        store,
                        &name,
                        &mut root,
                        &recovery,
                        [&key].into_iter(),
                    )?;
                    store.cell_sync_draft_roots()?;
                    assert_eq!(store.name_users(&binding)?, [CellUser::Cell(root.cell)]);
                    assert!(store
                        .name_users(&family)?
                        .contains(&CellUser::Cell(root.cell)));
                    Ok::<_, CoreError>(())
                })
            })
            .unwrap();
        engine.command(crate::Transaction::Abort).unwrap();
    }
}
