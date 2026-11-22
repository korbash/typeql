//! Lua records become typed physical contracts, separately from logical cells.
use super::*;
use crate::lua_boundary::{
    DimensionInput, DisplayScope, ExpressionSite, NamedSource, PhysicalInput, TableBinding,
};
use crate::storage::{bindings::*, CellInput, CellNameKey, NameNamespace, ProjectName};

pub(super) struct RecoveryDeclaration {
    recovery: Recovery,
    origin: NameOwner,
    location: Option<DeclarationLocation>,
}

fn binding_key(value: &impl serde::Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(crate::storage::canonical_key(value)?)
    ))
}
impl Graph {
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
        domain: &CellId,
        contract: Contract,
        origin: NameOwner,
    ) -> Result<()> {
        crate::context::with(|c| {
            c.store.cell_check_export(
                &CellNameKey::Project(ProjectName::Binding(key.into())),
                None,
            )?;
            let owner = origin.declared_by.clone();
            let factory = origin.is_factory();
            c.store.physical_put(
                key,
                &PhysicalBinding {
                    owner,
                    factory,
                    contract,
                },
            )?;
            c.store.cell_put_name(
                &CellNameKey::Project(ProjectName::Binding(key.into())),
                &CellName {
                    source: None,
                    cell: domain.clone(),
                    metadata: NameMetadata::new(origin, NameProvenance::PhysicalBinding),
                },
            )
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
        let (selection, scope) = self.physical_selection(&domain, scope)?;
        let TableBinding { database, table } = storage;
        if database.is_empty() || table.is_empty() {
            return Err("materialized_as requires nonempty database and table".into());
        }
        let origin = crate::context::with(|c| c.store.name_owner(site.location.as_ref()))?;
        let key = binding_key(&(
            "representation",
            &origin.declared_by,
            &domain,
            &scope,
            &database,
            &table,
        ))?;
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
            &domain,
            Contract::Representation(Representation {
                domain: domain_ref,
                selection: selection_ref,
                scope,
                storage: Storage::Table { database, table },
            }),
            origin,
        )?;
        self.binding_read_columns(&key)?;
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
        let (selection, scope) = self.physical_selection(&domain, scope)?;
        let members = crate::context::with(|c| columns(&c.store, &selection))?;
        let mut types = BTreeMap::new();
        for (name, cell) in members {
            let result = crate::context::with(|c| c.store.cell_result_required(&cell))?;
            let crate::semantic_plan::values::StaticType::Metric(dtype) = result.r#type else {
                return Err("catalog columns must be metrics".into());
            };
            types.insert(name, dtype.result);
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
        let origin = crate::context::with(|c| c.store.name_owner(site.location.as_ref()))?;
        // Row literals are physical data. They never participate in cell identity.
        let key = binding_key(&("catalog", &origin.declared_by, &domain, &scope, &label))?;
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
            &domain,
            Contract::Representation(Representation {
                domain: domain_ref,
                selection: selection_ref,
                scope,
                storage: Storage::Finite { rows },
            }),
            origin,
        )?;
        self.binding_read_columns(&key)?;
        self.values
            .insert(site.reference.clone(), AddressValue::Physical(key));
        Ok(())
    }
    fn binding_read_columns(&self, key: &str) -> Result<()> {
        let binding = crate::context::with(|c| c.store.physical_binding(key))?
            .ok_or("physical source is missing")?;
        let Contract::Representation(source) = binding.contract else {
            return Err("physical read requires a representation".into());
        };
        let domain = crate::context::with(|c| source.domain.cell(&c.store))?;
        let cell = complete(CellFormula {
            operation: Operation::ImplementationRead(key.to_owned()),
            inputs: vec![CellInput::Cell(domain)],
        })?;
        let columns =
            crate::context::with(|c| columns(&c.store, &source.selection.cell(&c.store)?))?;
        let namespace = NameNamespace::Columns {
            binding: key.into(),
        };
        for (name, _) in columns {
            let field = complete(CellFormula {
                operation: Operation::ImplementationColumn(name.clone()),
                inputs: vec![
                    CellInput::Cell(cell.clone()),
                    CellInput::Cell(crate::context::with(|c| source.selection.cell(&c.store))?),
                ],
            })?;
            let key = CellNameKey::metric(namespace.clone(), name, cell);
            crate::context::with(|c| {
                c.store.cell_put_name(
                    &key,
                    &CellName {
                        source: None,
                        cell: field,
                        metadata: NameMetadata::new(
                            NameOwner::new(binding.owner.clone(), binding.factory),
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
        let key = self.physical_binding_key(input)?;
        let binding = crate::context::with(|c| c.store.physical_binding(&key))?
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
        decoded: DimensionInput,
        decoded_scope: &DisplayScope,
        sources: Vec<NamedSource>,
        identity: String,
    ) -> Result<()> {
        let target = self.syntax_cell(target)?;
        let decoded = self.syntax_cell(decoded)?;
        if target_scope.namespace.is_none() {
            return Err("from requires an explicit target namespace/view".into());
        }
        let (target_selection, target_view) = self.physical_selection(&target, target_scope)?;
        let (decoded_selection, decoded_view) = self.physical_selection(&decoded, decoded_scope)?;
        let sources = sources
            .into_iter()
            .map(|source| Ok((source.name, self.physical_binding_key(source.value)?)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        if sources.is_empty() {
            return Err("from requires at least one explicitly selected source".into());
        }
        let origin = crate::context::with(|c| c.store.name_owner(site.location.as_ref()))?;
        let key = binding_key(&(
            "recovery",
            &origin.declared_by,
            &target,
            &target_view,
            &sources,
        ))?;
        let (target_ref, target_selection_ref, decoded_ref, decoded_selection_ref) =
            crate::context::with(|c| {
                let binding = CellNameKey::Project(ProjectName::Binding(key.clone()));
                c.store.cell_check_export(&binding, None)?;
                if let Some(other) = self.recoveries.get(&key) {
                    if c.store.cell_get_name(&other.recovery.target.0)?.is_some() {
                        return Err(format!("duplicate export {binding}").into());
                    }
                }
                Ok::<_, CoreError>((
                    c.store
                        .physical_input(&key, "target", target.clone(), origin.clone())?,
                    c.store.physical_input(
                        &key,
                        "target_selection",
                        target_selection,
                        origin.clone(),
                    )?,
                    c.store
                        .physical_input(&key, "decoded", decoded, origin.clone())?,
                    c.store.physical_input(
                        &key,
                        "decoded_selection",
                        decoded_selection,
                        origin.clone(),
                    )?,
                ))
            })?;
        let recovery = Recovery {
            target: target_ref,
            target_selection: target_selection_ref,
            target_view,
            identity,
            decoded: decoded_ref,
            decoded_selection: decoded_selection_ref,
            decoded_view,
            sources,
            constraints: DeclaredConstraints {
                complete: true,
                unique: true,
                nonnull: true,
                identity_image: true,
            },
        };
        self.recoveries.insert(
            key,
            RecoveryDeclaration {
                recovery,
                origin,
                location: site.location.clone(),
            },
        );
        Ok(())
    }

    pub(crate) fn publish_recoveries(&mut self) -> Result<()> {
        if self.recoveries.is_empty() {
            return Ok(());
        }
        let store = &crate::context::current().store;
        let mut declarations = BTreeMap::new();
        let mut candidates = BTreeMap::new();
        let mut column_failures = Vec::new();
        for (key, declaration) in std::mem::take(&mut self.recoveries) {
            // An unsuccessful Lua module has already lost its named inputs.
            if store.cell_get_name(&declaration.recovery.target.0)?.is_none() {
                continue;
            }
            match store.physical_validate_columns(&declaration.recovery) {
                Ok(()) => {
                    candidates.insert(key.clone(), declaration.recovery.clone());
                    declarations.insert(key, declaration);
                }
                Err(error) if error.invalidates_command() => return Err(error),
                Err(error) => column_failures.push((key, declaration, error)),
            }
        }
        loop {
            let mut rejected = Vec::new();
            for (key, recovery) in &candidates {
                if let Err(error) = store.physical_validate_decoder(key, recovery, &candidates) {
                    rejected.push((key.clone(), error));
                }
            }
            if rejected.is_empty() {
                break;
            }
            // Reject every failure from this candidate set together. A surviving
            // decoder must also pass after invalid implementations are removed.
            for (key, error) in rejected {
                candidates.remove(&key);
                let declaration = declarations.remove(&key).expect("recovery declaration");
                reject_recovery(store, declaration, error)?;
            }
        }
        // Preserve decoder diagnostics for ill-typed declarations without using
        // those declarations to satisfy another implementation's lookups.
        for (key, declaration, column_error) in column_failures {
            let error = store
                .physical_validate_decoder(&key, &declaration.recovery, &candidates)
                .err()
                .unwrap_or(column_error);
            reject_recovery(store, declaration, error)?;
        }
        for (key, declaration) in declarations {
            let target = declaration.recovery.target.cell(store)?;
            self.physical_publish(
                &key,
                &target,
                Contract::Recovery(declaration.recovery),
                declaration.origin,
            )?;
        }
        Ok(())
    }
}

fn reject_recovery(
    store: &crate::storage::Store,
    declaration: RecoveryDeclaration,
    error: CoreError,
) -> Result<()> {
    if error.invalidates_command() {
        return Err(error);
    }
    if let Some(location) = declaration.location {
        let cell = complete(CellFormula {
            operation: Operation::Error(error.to_string()),
            inputs: vec![],
        })?;
        store.cell_publish_error_at(
            &cell,
            DiagnosticSite::from(location),
            Some(declaration.origin),
            "",
            "binding_from",
        )?;
    }
    let recovery = declaration.recovery;
    for input in [
        recovery.target,
        recovery.target_selection,
        recovery.decoded,
        recovery.decoded_selection,
    ] {
        store.cell_delete_name(&input.0)?;
    }
    Ok(())
}
