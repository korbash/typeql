//! One mutable candidate at each exact address. Draft rows use the same keys.
use super::*;
use crate::storage::bindings::{BindingKind, Contract, PhysicalBinding};
#[cfg(test)]
use serde_json::json;
use std::collections::BTreeMap;

fn owner(name: &Name) -> &str {
    name.metadata.owner()
}

/// Names of one physical binding. Table bindings are keyed by the published
/// object, so two modules publishing one table share these keys.
fn binding_member(key: &NameKey) -> bool {
    matches!(
        key,
        NameKey::Project(ProjectName::Binding(_) | ProjectName::BindingInput { .. })
    )
}

/// The saved contract of a binding parked by `module`.
fn parked_contract(key: &NameKey) -> Option<String> {
    match key {
        NameKey::Project(ProjectName::Parked { module, key }) => match key.as_ref() {
            NameKey::Project(ProjectName::Binding(binding)) => Some(format!("{binding}@{module}")),
            _ => None,
        },
        _ => None,
    }
}

#[derive(Default)]
pub(in crate::storage) struct Draft {
    pub(in crate::storage) depth: usize,
    pub(in crate::storage) wave: bool,
    retiring: BTreeMap<(String, bool), BTreeSet<NameKey>>,
    modules_replaced: std::collections::HashSet<String>,
    factories_replaced: std::collections::HashSet<String>,
    names: BTreeMap<NameKey, Option<Name>>,
    /// `names` by ordered prefix, so a prefix query reads only its range of
    /// the draft instead of every name staged by the build (review 8, 4.5).
    by_prefix: BTreeMap<Vec<u8>, BTreeSet<NameKey>>,
    bindings: BTreeMap<String, PhysicalBinding>,
    exports: BTreeMap<String, BTreeSet<NameKey>>,
    changes: BTreeSet<NameKey>,
}

impl Draft {
    fn stage(&mut self, key: NameKey, value: Option<Name>) {
        self.by_prefix
            .entry(key.ordered_prefix())
            .or_default()
            .insert(key.clone());
        self.names.insert(key, value);
    }

    /// Staged names whose ordered prefix starts with `prefix`.
    fn staged_with_prefix<'a>(
        &'a self,
        prefix: &'a [u8],
    ) -> impl Iterator<Item = (&'a NameKey, &'a Option<Name>)> + 'a {
        self.by_prefix
            .range::<[u8], _>((
                std::ops::Bound::Included(prefix),
                std::ops::Bound::Unbounded,
            ))
            .take_while(move |(ordered, _)| ordered.starts_with(prefix))
            .flat_map(|(_, keys)| keys.iter())
            .map(|key| (key, &self.names[key]))
    }
}

impl Store {
    pub(crate) fn saved_name_context(&self) -> Option<(String, bool)> {
        self.saved_name_owner.borrow().clone()
    }

    pub(crate) fn cell_declaration_retiring(&self, module: &str, key: &NameKey) -> bool {
        self.name_draft.borrow().as_ref().is_some_and(|draft| {
            draft
                .retiring
                .iter()
                .any(|((owner, _), keys)| owner == module && keys.contains(key))
        })
    }

    pub(crate) fn cell_check_export(
        &self,
        key: &NameKey,
        reference: Option<&str>,
    ) -> Result<Option<Name>> {
        if let Some(namespace) = key.publication_namespace() {
            NameNamespace::check_publication(namespace)?;
        }
        let Some(candidate) = self.cell_get_name(key)? else {
            return Ok(None);
        };
        if self.saved_name_context().is_some_and(|(module, _)| {
            owner(&candidate) == module && self.cell_declaration_retiring(&module, key)
        }) {
            return Ok(None);
        }
        if reference.is_some() && candidate.metadata.declaration_ref() == reference {
            return Ok(Some(candidate));
        }
        // A failed publication only carries its cause to readers; a later
        // assignment of the key is reported for itself.
        if self.cell_failed_publication(&candidate)? {
            return Ok(None);
        }
        // Another module's publication of the same key is ordered by the
        // names table (`cell_put_name`), independently of execution order.
        if (key.public_export() || binding_member(key))
            && self
                .saved_name_context()
                .is_some_and(|(module, _)| owner(&candidate) != module)
        {
            return Ok(None);
        }
        Err(crate::error::SemanticError::new(
            crate::error::SemanticErrorKind::DuplicateDeclaration,
            format!("duplicate export {key}"),
        )
        .into())
    }

    /// An exact metric key admits one publication. Equal domains under
    /// different keys are the family validation's concern (one graph check).
    pub(crate) fn cell_check_metric_declaration(
        &self,
        key: &crate::semantic_plan::identity::MetricDeclKey,
    ) -> Result<()> {
        self.cell_check_export(&key.name_key(), None).map(|_| ())
    }

    pub(crate) fn cell_dimension_domain(
        &self,
        cell: &CellId,
    ) -> Result<Option<crate::semantic_plan::domains::Domain>> {
        let mut fetch = |id: &CellId| self.population_cell(id);
        let (formula, value) = fetch(cell)?;
        crate::semantic_plan::domains::Domain::dimension_with_formulas(
            &formula,
            &value,
            &mut fetch,
            Some(&|id| self.cell_formula(id)),
        )
    }

    pub(crate) fn cell_display_value(
        &self,
        domain: &crate::semantic_plan::domains::Domain,
    ) -> Result<Option<Name>> {
        let mut selected = None;
        for (key, value) in self.cell_name_prefix(NameKey::DISPLAY_PREFIX)? {
            if self.cell_declaration_retiring(value.metadata.owner(), &key) {
                continue;
            }
            let expected = self
                .cell_formula(&value.cell)?
                .ok_or("missing display formula")?;
            let Some(CellInput::Cell(receiver)) = expected.inputs.first() else {
                return Err("display formula has no receiver".into());
            };
            if let Some(previous) = self.cell_dimension_domain(receiver)? {
                if domain.equivalent(&previous)? {
                    if selected.is_some() {
                        return Err("duplicate _value display setting for dimension".into());
                    }
                    selected = Some(value);
                }
            }
        }
        Ok(selected)
    }

    pub(crate) fn cell_display_value_for_type(
        &self,
        dtype: &crate::semantic_plan::Type,
    ) -> Result<Option<CellId>> {
        use crate::{semantic_plan::domains::Domain, sets::Node};
        let mut dtype = dtype;
        loop {
            if let Some(setting) = self.cell_display_value(&Domain::typed(dtype.clone()))? {
                return Ok(Some(setting.cell));
            }
            dtype = match dtype.refinement_parent() {
                Some(parent) => parent,
                None => match dtype.set_node() {
                    Some(Node::Literal { primitive, .. }) => primitive,
                    _ => return Ok(None),
                },
            };
        }
    }

    pub(crate) fn cell_check_dimension_declaration(
        &self,
        namespace: &str,
        name: &str,
        reference: &str,
    ) -> Result<()> {
        self.cell_check_export(&NameKey::object(namespace, name), Some(reference))
            .map(|_| ())
    }

    pub(crate) fn saved_names_begin(&self, module: &str) -> Result<()> {
        if self.name_draft.borrow().is_some() {
            return Err("name publication already active".into());
        }
        *self.name_draft.borrow_mut() = Some(Draft {
            depth: 1,
            wave: true,
            ..Default::default()
        });
        *self.saved_name_owner.borrow_mut() = Some((module.into(), true));
        self.module_files.borrow_mut().clear();
        Ok(())
    }

    pub(crate) fn saved_name_scope(
        &self,
        module: &str,
        factory: bool,
        replace: bool,
    ) -> Result<()> {
        let replace_errors = {
            let mut current = self.name_draft.borrow_mut();
            if let Some(draft) = current.as_mut().filter(|draft| draft.wave && replace) {
                let first = !draft.modules_replaced.contains(module)
                    && !draft.factories_replaced.contains(module);
                if factory {
                    draft.factories_replaced.insert(module.into());
                } else {
                    draft.modules_replaced.insert(module.into());
                }
                Some(first)
            } else {
                None
            }
        };
        if let Some(replace_errors) = replace_errors {
            if !factory {
                self.clear_namespace_callables(module)?;
            }
            let keys = self.cell_module_export_keys(module)?;
            if let Some(draft) = self.name_draft.borrow_mut().as_mut() {
                draft.exports.entry(module.into()).or_default();
            }
            for key in keys {
                if self.cell_get_name(&key)?.is_some_and(|value| {
                    owner(&value) == module && value.metadata.is_factory() == factory
                }) {
                    if let Some(draft) = self.name_draft.borrow_mut().as_mut() {
                        draft
                            .exports
                            .get_mut(module)
                            .expect("current module")
                            .remove(&key);
                        // Memo roots stay live until this wave knows which calls were used.
                        if !key.call_output() {
                            draft
                                .retiring
                                .entry((module.into(), factory))
                                .or_default()
                                .insert(key);
                        }
                    }
                }
            }
            if replace_errors {
                for (key, _) in self.cell_diagnostic_names(Some(module))? {
                    self.cell_delete_name(&key)?;
                }
            }
        }
        *self.saved_name_owner.borrow_mut() = Some((module.into(), factory));
        Ok(())
    }

    pub(crate) fn saved_name_scope_finish(
        &self,
        module: &str,
        factory: bool,
    ) -> Result<Vec<NameKey>> {
        let keys = self
            .name_draft
            .borrow_mut()
            .as_mut()
            .and_then(|draft| draft.retiring.remove(&(module.into(), factory)))
            .unwrap_or_default();
        for key in &keys {
            self.remove_owned_name(key, module, Some(factory))?;
        }
        let mut changed = keys;
        if let Some(draft) = self.name_draft.borrow().as_ref() {
            changed.extend(draft.exports.get(module).into_iter().flatten().cloned());
        }
        Ok(changed.into_iter().collect())
    }

    fn remove_owned_name(&self, key: &NameKey, module: &str, phase: Option<bool>) -> Result<()> {
        if self.cell_get_name(key)?.is_some_and(|value| {
            owner(&value) == module
                && phase.is_none_or(|factory| value.metadata.is_factory() == factory)
        }) {
            self.cell_delete_name(key)?;
        }
        Ok(())
    }

    pub(crate) fn saved_name_failure(&self, module: &str, factory: bool) -> Result<()> {
        for key in self.cell_module_export_keys(module)? {
            if !matches!(key, NameKey::Diagnostic { .. }) {
                self.remove_owned_name(&key, module, factory.then_some(true))?;
            }
        }
        Ok(())
    }

    /// A module whose Lua failed during this execution. Its names other
    /// than publications (physical contracts, memoized call outputs, scopes)
    /// retire at once; the publications it already flushed stay for
    /// `record_failed_execution`, which binds them to the failure, so their
    /// readers inherit the cause instead of reporting missing names. A failed
    /// factory call retires its publications.
    pub(crate) fn saved_execution_failure(&self, module: &str, factory: bool) -> Result<()> {
        if factory {
            return self.saved_name_failure(module, true);
        }
        for key in self.cell_module_export_keys(module)? {
            if !key.public_export() && !matches!(key, NameKey::Diagnostic { .. }) {
                self.remove_owned_name(&key, module, None)?;
            }
        }
        Ok(())
    }

    /// Names of a module that did not complete. `executed`: its Lua ran
    /// and failed, and its published declarations take the failure `root`
    /// (a cold build runs it as well). Otherwise a syntax error kept it from
    /// running: a cold build never executes it and has none of its names
    /// (architecture §6.5).
    pub(crate) fn cell_invalidate_failed_names(
        &self,
        module: &str,
        path: &str,
        root: &CellId,
        executed: bool,
    ) -> Result<()> {
        let mut keys = self.cell_module_export_keys(module)?;
        keys.extend(self.source_export_names(path)?);
        for key in keys {
            if matches!(key, NameKey::Diagnostic { .. }) {
                continue;
            }
            let Some(mut candidate) = self.cell_get_name(&key)? else {
                continue;
            };
            let owned = owner(&candidate) == module;
            // Readers of a publication of an executed module inherit its
            // failure; other names of the module retire with it.
            if owned && !(executed && key.public_export()) {
                self.remove_owned_name(&key, module, None)?;
            } else if key.call_output()
                || matches!(
                    key,
                    NameKey::Project(ProjectName::Binding(_) | ProjectName::Recovery { .. })
                )
            {
                self.remove_owned_name(&key, module, None)?;
            } else if owned
                || candidate
                    .metadata
                    .definition()
                    .is_some_and(|location| location.path == path)
            {
                candidate.cell = *root;
                candidate.source = None;
                candidate.metadata.blocked_metric_key = None;
                self.set_name(&key, Some(candidate))?;
            }
        }
        Ok(())
    }

    fn cell_module_export_keys(&self, module: &str) -> Result<BTreeSet<NameKey>> {
        let mut keys = self
            .module_export_names(module)?
            .into_iter()
            .collect::<BTreeSet<_>>();
        if let Some(draft) = self.name_draft.borrow().as_ref() {
            keys.extend(draft.exports.get(module).into_iter().flatten().cloned());
        }
        Ok(keys)
    }

    fn owned_keys(&self, keys: BTreeSet<NameKey>, module: &str) -> Result<Vec<NameKey>> {
        keys.into_iter()
            .filter_map(|key| match self.cell_get_name(&key) {
                Ok(Some(value)) if owner(&value) == module => Some(Ok(key)),
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            })
            .collect()
    }

    pub(crate) fn cell_module_exports(&self, module: &str) -> Result<Vec<NameKey>> {
        self.owned_keys(self.cell_module_export_keys(module)?, module)
    }

    /// Publish staged rows into the same outer writer transaction.
    pub(crate) fn cell_sync_draft_roots(&self) -> Result<()> {
        let current = self.name_draft.borrow();
        let Some(draft) = current.as_ref() else {
            return Ok(());
        };
        for key in &draft.changes {
            self.store_draft_name(draft, key)?;
        }
        Ok(())
    }

    pub(super) fn cell_sync_wave_roots(&self, keys: &BTreeSet<NameKey>) -> Result<()> {
        let current = self.name_draft.borrow();
        let Some(draft) = current.as_ref() else {
            return Ok(());
        };
        for key in keys {
            if draft.names.contains_key(key) {
                self.store_draft_name(draft, key)?;
            }
        }
        Ok(())
    }

    pub(crate) fn take_cell_name_changes(&self) -> Result<BTreeSet<NameKey>> {
        let mut current = self.name_draft.borrow_mut();
        let Some(draft) = current.as_mut() else {
            return Ok(BTreeSet::new());
        };
        // An intermediate binding may already have users even if it was
        // changed back within this wave.
        let mut changed = std::mem::take(&mut draft.changes);
        let subscriptions = changed
            .iter()
            .flat_map(NameKey::subscriptions)
            .collect::<Vec<_>>();
        changed.extend(subscriptions);
        Ok(changed)
    }

    pub(crate) fn saved_names_end(&self) {
        self.saved_name_owner.borrow_mut().take();
    }

    #[cfg(test)]
    pub(crate) fn cell_names_begin(&self) {
        let mut current = self.name_draft.borrow_mut();
        current.get_or_insert_with(Draft::default).depth += 1;
    }

    pub(crate) fn cell_names_outermost(&self) -> bool {
        self.name_draft
            .borrow()
            .as_ref()
            .is_some_and(|draft| draft.depth == 1)
    }

    pub(crate) fn cell_names_prepare(&self) -> Result<()> {
        let (unfinished, missing_factories, retiring_calls) = {
            let current = self.name_draft.borrow();
            let draft = current.as_ref().ok_or("no name publication")?;
            if draft.depth != 1 {
                return Ok(());
            }
            let unfinished = draft.retiring.keys().cloned().collect::<Vec<_>>();
            let missing_factories = draft
                .modules_replaced
                .difference(&draft.factories_replaced)
                .cloned()
                .collect::<Vec<_>>();
            let retiring_calls = draft
                .modules_replaced
                .iter()
                .map(|module| (module, None))
                .chain(
                    draft
                        .factories_replaced
                        .difference(&draft.modules_replaced)
                        .map(|module| (module, Some(true))),
                )
                .map(|(module, phase)| {
                    (
                        module.clone(),
                        phase,
                        draft.exports.get(module).cloned().unwrap_or_default(),
                    )
                })
                .collect::<Vec<_>>();
            (unfinished, missing_factories, retiring_calls)
        };
        for (module, factory) in unfinished {
            self.saved_name_scope_finish(&module, factory)?;
        }
        for module in missing_factories {
            for key in self.cell_module_export_keys(&module)? {
                self.remove_owned_name(&key, &module, Some(true))?;
            }
        }
        for (module, phase, used) in retiring_calls {
            for key in self.module_export_names(&module)? {
                if key.call_output() && !used.contains(&key) {
                    self.remove_owned_name(&key, &module, phase)?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn cell_names_finish(&self) -> Result<()> {
        self.cell_names_prepare()?;
        let draft = {
            let mut current = self.name_draft.borrow_mut();
            let draft = current.as_mut().ok_or("no name publication")?;
            draft.depth -= 1;
            if draft.depth != 0 {
                return Ok(());
            }
            current.take().unwrap()
        };
        for key in &draft.changes {
            self.store_draft_name(&draft, key)?;
        }
        for (module, keys) in draft.exports {
            let mut published = self
                .module_export_names(&module)?
                .into_iter()
                .collect::<BTreeSet<_>>();
            published.extend(keys);
            self.module_save_exports(&module, self.owned_keys(published, &module)?)?;
        }
        Ok(())
    }

    fn store_draft_name(&self, draft: &Draft, key: &NameKey) -> Result<()> {
        // A saved Name does not depend on which modules executed in the run.
        let saved = draft.names.get(key).and_then(Option::as_ref).map(|value| {
            let mut value = value.clone();
            value.metadata.forget_declaration_ref();
            value
        });
        let value = saved.as_ref();
        self.store_name(key, value)?;
        if let (Some(_), NameKey::Project(ProjectName::Binding(key))) = (value, key) {
            if let Some(binding) = draft.bindings.get(key) {
                self.physical_put(key, binding)?;
            }
        }
        if let (Some(_), Some(key)) = (value, parked_contract(key)) {
            if let Some(binding) = draft.bindings.get(&key) {
                self.physical_put(&key, binding)?;
            }
        }
        Ok(())
    }

    pub(crate) fn stage_physical_binding(
        &self,
        key: &str,
        root: CellId,
        contract: Contract,
        origin: NameOwner,
        definition: Option<crate::lua_boundary::DeclarationLocation>,
    ) -> Result<()> {
        let address = NameKey::Project(ProjectName::Binding(key.into()));
        let kind = contract.kind();
        let binding = PhysicalBinding {
            owner: origin.declared_by.clone(),
            factory: origin.is_factory(),
            contract,
        };
        let name = Name {
            source: None,
            cell: root,
            metadata: NameMetadata::new(
                origin,
                NameProvenance::PhysicalBinding { kind, definition },
            ),
        };
        self.cell_put_name(&address, &name)?;
        if !self
            .cell_get_name(&address)?
            .is_some_and(|holder| holder.cell == root && owner(&holder) == owner(&name))
        {
            // Parked behind another module's table: that module's object
            // reports the duplicate; the contract waits with the parked Name.
            let parked = Self::parked_key(&address, owner(&name));
            let key = parked_contract(&parked).expect("a parked binding");
            return self.stage_contract(&parked, &key, binding);
        }
        self.cell_publish_error(
            &root,
            &name.metadata,
            DiagnosticSubject::Name(address.clone()),
        )?;
        if let Some(draft) = self.name_draft.borrow_mut().as_mut() {
            draft.stage(address.clone(), Some(name.clone()));
        }
        if kind == BindingKind::Recovery {
            self.save_recovery_population(key, &root, &name.metadata, false)?;
        }
        self.stage_contract(&address, key, binding)
    }

    pub(crate) fn population_cell(&self, cell: &CellId) -> Result<(Formula, CellResult)> {
        Ok((
            self.cell_formula(cell)?
                .ok_or("missing declaration domain formula")?,
            self.cell_result_required(cell)?,
        ))
    }

    fn recovery_population_key(&self, target: &CellId) -> Result<Option<String>> {
        use crate::semantic_plan::values::{population_key, population_of};
        let fetch = |cell: &CellId| self.population_cell(cell);
        let (formula, value) = fetch(target)?;
        population_of(value.value)
            .map(|source| population_key(&source, &formula, fetch))
            .transpose()
    }

    pub(crate) fn save_recovery_population(
        &self,
        binding: &str,
        target: &CellId,
        metadata: &NameMetadata,
        failed: bool,
    ) -> Result<()> {
        let Some(key) = self.recovery_population_key(target)? else {
            return Ok(());
        };
        let opposite = NameKey::Project(ProjectName::RecoveryPopulation {
            key: key.clone(),
            failed: !failed,
        });
        if self.recovery_population_binding(&opposite)?.as_deref() == Some(binding) {
            self.cell_delete_name(&opposite)?;
        }
        self.cell_put_name(
            &NameKey::Project(ProjectName::RecoveryPopulation { key, failed }),
            &Name {
                source: Some(NameKey::Project(ProjectName::Binding(binding.into()))),
                cell: *target,
                metadata: NameMetadata::new(
                    metadata.owner_origin(),
                    NameProvenance::ImplementationInput,
                ),
            },
        )
    }

    pub(crate) fn drop_recovery_population(&self, binding: &str, target: &CellId) -> Result<()> {
        let Some(key) = self.recovery_population_key(target)? else {
            return Ok(());
        };
        for failed in [false, true] {
            let population = NameKey::Project(ProjectName::RecoveryPopulation {
                key: key.clone(),
                failed,
            });
            if self.recovery_population_binding(&population)?.as_deref() == Some(binding) {
                self.cell_delete_name(&population)?;
            }
        }
        Ok(())
    }

    pub(crate) fn retain_recovery_population(&self, binding: &str, target: &CellId) -> Result<()> {
        let Some(key) = self.recovery_population_key(target)? else {
            return Ok(());
        };
        let source = NameKey::Project(ProjectName::Binding(binding.into()));
        for failed in [false, true] {
            let population = NameKey::Project(ProjectName::RecoveryPopulation {
                key: key.clone(),
                failed,
            });
            if let Some(stored) = self.cell_stored_name(&population)? {
                if stored.source.as_ref() == Some(&source) {
                    self.cell_put_name(&population, &stored)?;
                }
            }
        }
        Ok(())
    }

    fn recovery_population_binding(&self, key: &NameKey) -> Result<Option<String>> {
        match self.cell_get_name(key)? {
            None => Ok(None),
            Some(Name {
                source: Some(NameKey::Project(ProjectName::Binding(binding))),
                ..
            }) => Ok(Some(binding)),
            Some(_) => Err("recovery population has no binding".into()),
        }
    }

    pub(crate) fn selected_recovery(
        &self,
        population: &str,
    ) -> Result<Option<(String, super::super::bindings::Recovery)>> {
        for failed in [false, true] {
            let key = NameKey::Project(ProjectName::RecoveryPopulation {
                key: population.into(),
                failed,
            });
            let Some(binding) = self.recovery_population_binding(&key)? else {
                continue;
            };
            let Some(contract) = self.checked_physical_binding(&binding)? else {
                continue;
            };
            let Contract::Recovery(recovery) = contract.contract else {
                return Err("population binding has no recovery contract".into());
            };
            return Ok(Some((binding, recovery)));
        }
        Ok(None)
    }

    /// Save `binding` under `key` with the Name at `address`.
    fn stage_contract(&self, address: &NameKey, key: &str, binding: PhysicalBinding) -> Result<()> {
        if let Some(draft) = self.name_draft.borrow_mut().as_mut() {
            draft.changes.insert(address.clone());
            draft.bindings.insert(key.into(), binding);
            return Ok(());
        }
        self.physical_put(key, &binding)
    }

    /// The contract waiting with a parked binding Name.
    fn parked_binding(&self, parked: &NameKey) -> Result<Option<PhysicalBinding>> {
        let Some(key) = parked_contract(parked) else {
            return Ok(None);
        };
        if let Some(binding) = self
            .name_draft
            .borrow()
            .as_ref()
            .and_then(|draft| draft.bindings.get(&key))
        {
            return Ok(Some(binding.clone()));
        }
        self.physical_binding(&key)
    }

    pub(in crate::storage) fn draft_physical_binding(
        &self,
        key: &str,
    ) -> Option<Option<PhysicalBinding>> {
        let current = self.name_draft.borrow();
        let draft = current.as_ref()?;
        match draft
            .names
            .get(&NameKey::Project(ProjectName::Binding(key.into())))?
        {
            Some(_) => draft.bindings.get(key).cloned().map(Some),
            None => Some(None),
        }
    }

    /// Current binding keys of one kind with the cause of each failed root.
    pub(in crate::storage) fn binding_keys_with_causes(
        &self,
        kind: BindingKind,
    ) -> Result<Vec<(String, Option<crate::CoreError>)>> {
        self.cell_name_prefix(NameKey::BINDING_PREFIX)?
            .into_iter()
            .filter_map(|(address, name)| {
                if !matches!(name.metadata.provenance, NameProvenance::PhysicalBinding { kind: actual, .. } if kind == actual)
                    || self.cell_declaration_retiring(name.metadata.owner(), &address)
                {
                    return None;
                }
                match address {
                    NameKey::Project(ProjectName::Binding(key)) => Some((key, name.cell)),
                    _ => None,
                }
            })
            .map(|(key, cell)| match self.cell_result_required(&cell)?.value {
                crate::semantic_plan::values::Value::Error(cause) => Ok((key, Some(cause.into()))),
                _ => Ok((key, None)),
            })
            .collect()
    }

    pub(in crate::storage) fn published_binding_keys(
        &self,
        kind: BindingKind,
    ) -> Result<Vec<String>> {
        Ok(self
            .binding_keys_with_causes(kind)?
            .into_iter()
            .filter_map(|(key, cause)| cause.is_none().then_some(key))
            .collect())
    }

    pub(crate) fn cell_put_name(&self, key: &NameKey, value: &Name) -> Result<()> {
        if !(key.builtin() && matches!(value.metadata.provenance, NameProvenance::Builtin { .. })) {
            if let Some(namespace) = key.publication_namespace() {
                NameNamespace::check_publication(namespace)?;
            }
        }
        let value = value.clone();
        if value.metadata.owner().is_empty() {
            return Err(crate::CoreError::Internal(
                "name publication has an empty module owner".into(),
            ));
        }
        if self.cell_formula(&value.cell)?.is_none() {
            return Err("name without a formula cell".into());
        }
        let factory = value.metadata.is_factory();
        let replace = self
            .name_draft
            .borrow_mut()
            .as_mut()
            .and_then(|draft| draft.retiring.get_mut(&(owner(&value).into(), factory)))
            .is_some_and(|keys| keys.remove(key));
        if replace {
            self.remove_owned_name(key, owner(&value), Some(factory))?;
        }
        if let Some(previous) = self.cell_get_name(key)? {
            if key.public_export() {
                if owner(&previous) != owner(&value)
                    && !self.cell_declaration_retiring(owner(&previous), key)
                {
                    // The first module in name order holds the key; any
                    // other waits on it with a duplicate diagnostic.
                    if owner(&value) > owner(&previous) {
                        return self.cell_park_publication(key, &value, &previous);
                    }
                    self.cell_park_publication(key, &previous, &value)?;
                } else {
                    if previous.cell == value.cell && !value.metadata.is_exported() {
                        self.capture_name(key, &previous);
                        return Ok(());
                    }
                    if previous.cell != value.cell {
                        self.cell_check_export(key, value.metadata.declaration_ref())?;
                    }
                }
            } else if binding_member(key)
                && owner(&previous) != owner(&value)
                && !self.cell_declaration_retiring(owner(&previous), key)
            {
                // A table published under one object key by two modules: its
                // binding follows the holder of that key (the first module in
                // name order); the other waits without a second diagnostic.
                if owner(&value) > owner(&previous) {
                    return self.cell_park(key, &value, None, false);
                }
                self.cell_park(key, &previous, None, false)?;
            }
        }
        self.capture_name(key, &value);
        if !key.builtin() && !matches!(key, NameKey::Diagnostic { .. }) {
            if let Some(draft) = self.name_draft.borrow_mut().as_mut() {
                draft
                    .exports
                    .entry(owner(&value).into())
                    .or_default()
                    .insert(key.clone());
            }
        }
        self.set_name(key, Some(value))
    }

    pub(crate) fn cell_failed_publication(&self, candidate: &Name) -> Result<bool> {
        Ok(
            matches!(candidate.metadata.provenance, NameProvenance::Export { .. })
                && matches!(
                    self.cell_formula(&candidate.cell)?,
                    Some(Formula {
                        operation: operation::Operation::Error(_),
                        ..
                    })
                ),
        )
    }

    fn parked_key(key: &NameKey, module: &str) -> NameKey {
        NameKey::Project(ProjectName::Parked {
            module: module.into(),
            key: Box::new(key.clone()),
        })
    }

    /// A Name that several modules declare, such as a namespace: the first
    /// module in name order holds the key and the others wait at their
    /// parked addresses without a diagnostic, so the holder does not depend
    /// on which modules executed (architecture §3.4, §6.3).
    pub(crate) fn cell_put_shared_name(&self, key: &NameKey, value: &Name) -> Result<()> {
        if let Some(previous) = self.cell_get_name(key)? {
            if owner(&previous) != owner(value)
                && !self.cell_declaration_retiring(owner(&previous), key)
            {
                if owner(value) > owner(&previous) {
                    return self.cell_park(key, value, None, false);
                }
                self.cell_park(key, &previous, None, false)?;
            }
        }
        self.cell_put_name(key, value)
    }

    /// The candidate of `module` for `key`: the one it holds, or the one it
    /// parked behind another module's publication.
    pub(crate) fn cell_own_candidate(&self, key: &NameKey, module: &str) -> Result<Option<Name>> {
        if let Some(holder) = self
            .cell_get_name(key)?
            .filter(|holder| owner(holder) == module)
        {
            return Ok(Some(holder));
        }
        Ok(self
            .cell_get_name(&Self::parked_key(key, module))?
            .map(|mut waiting| {
                waiting.metadata.blocked_metric_key = None;
                waiting
            }))
    }

    /// Keep `value` at its parked address, subscribed to `key`, and report
    /// it as a duplicate of the holder's publication.
    fn cell_park_publication(&self, key: &NameKey, value: &Name, holder: &Name) -> Result<()> {
        self.cell_park(key, value, Some(holder), false)
    }

    /// A publication of the holder's module on another receiver whose domain
    /// is proved equal: parked and reported like a duplicate of another module.
    pub(crate) fn cell_park_duplicate(
        &self,
        key: &NameKey,
        value: &Name,
        holder: &Name,
    ) -> Result<()> {
        // Like a rejected publication, the duplicate also names its own site.
        self.cell_park(key, value, Some(holder), true)
    }

    fn cell_park(
        &self,
        key: &NameKey,
        value: &Name,
        holder: Option<&Name>,
        own_site: bool,
    ) -> Result<()> {
        let module = owner(value).to_owned();
        let parked = Self::parked_key(key, &module);
        if let Some(draft) = self.name_draft.borrow_mut().as_mut() {
            if let Some(keys) = draft
                .retiring
                .get_mut(&(module.clone(), value.metadata.is_factory()))
            {
                keys.remove(&parked);
            }
            draft
                .exports
                .entry(module.clone())
                .or_default()
                .insert(parked.clone());
        }
        self.cell_remove_parked_diagnostics(&parked)?;
        let mut waiting = value.clone();
        waiting.metadata.blocked_metric_key = Some(key.clone());
        self.capture_name(&parked, &waiting);
        self.set_name(&parked, Some(waiting))?;
        let (Some(holder), Some(location)) = (holder, value.metadata.definition().cloned()) else {
            return Ok(());
        };
        let message = format!("duplicate export {key}");
        let cell = self.cell_put(&Formula {
            operation: operation::Operation::Error(message.clone()),
            inputs: vec![],
        })?;
        self.cell_complete(
            &cell,
            &crate::semantic_plan::values::Completed::new(
                crate::semantic_plan::values::Value::Error(message.into()),
                crate::semantic_plan::values::StaticType::Error,
            )?,
        )?;
        let mut site = DiagnosticSite::from(location.clone());
        site.related = holder.metadata.related(None).into_iter().collect();
        if own_site {
            site.related.push(location.clone().into());
        }
        let subject = DiagnosticSubject::Name(parked);
        let metadata =
            NameMetadata::diagnostic_name(value.metadata.owner_origin(), site, subject.clone());
        self.cell_publish_error(&cell, &metadata, subject)?;
        Ok(())
    }

    fn cell_remove_parked_diagnostics(&self, parked: &NameKey) -> Result<BTreeSet<NameKey>> {
        let NameKey::Project(ProjectName::Parked { module, .. }) = parked else {
            return Ok(BTreeSet::new());
        };
        let mut removed = BTreeSet::new();
        for (key, name) in self.cell_diagnostic_names(Some(module))? {
            if matches!(name.metadata.diagnostic_subject(), Some(DiagnosticSubject::Name(subject)) if subject == parked)
            {
                self.cell_delete_name(&key)?;
                removed.insert(key);
            }
        }
        Ok(removed)
    }

    /// A parked publication takes its key once the key is free. Its
    /// duplicate diagnostic retires with the parked address.
    pub(super) fn cell_promote_parked(
        &self,
        parked: &NameKey,
        candidate: &Name,
    ) -> Result<Option<BTreeSet<NameKey>>> {
        let NameKey::Project(ProjectName::Parked { key, .. }) = parked else {
            return Ok(None);
        };
        if self.cell_get_name(key)?.is_some()
            || self.cell_declaration_retiring(owner(candidate), parked)
        {
            return Ok(Some(BTreeSet::new()));
        }
        let mut value = candidate.clone();
        value.metadata.blocked_metric_key = None;
        let contract = self.parked_binding(parked)?;
        self.cell_delete_name(parked)?;
        self.cell_put_name(key, &value)?;
        if let (Some(contract), NameKey::Project(ProjectName::Binding(binding))) =
            (contract, key.as_ref())
        {
            if let Some(draft) = self.name_draft.borrow_mut().as_mut() {
                draft.stage((**key).clone(), Some(value.clone()));
            }
            self.stage_contract(key, binding, contract)?;
        }
        let mut moved = self.cell_remove_parked_diagnostics(parked)?;
        moved.extend([parked.clone(), (**key).clone()]);
        Ok(Some(moved))
    }

    pub(crate) fn cell_bind_composition(
        &self,
        domain: CellId,
        cell: CellId,
        origin: NameOwner,
    ) -> Result<()> {
        let key = NameKey::Project(ProjectName::Composition(domain));
        if let Some(mut previous) = self
            .cell_get_name(&key)?
            .filter(|previous| owner(previous) == origin.declared_by)
        {
            let old = previous.cell;
            previous.cell = cell;
            self.cell_retarget_candidate(&key, owner(&previous), &old, &cell)?;
            self.cell_put_name(&key, &previous)
        } else {
            // Modules declaring one dimension share its composition; the
            // holder does not depend on which of them executed.
            self.cell_put_shared_name(
                &key,
                &Name {
                    cell,
                    source: None,
                    metadata: NameMetadata::new(origin, NameProvenance::Composition),
                },
            )
        }
    }

    pub(in crate::storage) fn cell_update_name_metadata(
        &self,
        key: &NameKey,
        candidate: Name,
    ) -> Result<()> {
        self.set_name(key, Some(candidate))
    }

    fn set_name(&self, key: &NameKey, value: Option<Name>) -> Result<()> {
        if canonical_key(&self.cell_stored_name(key)?)? == canonical_key(&value)? {
            return Ok(());
        }
        if !key.builtin() {
            if let Some(draft) = self.name_draft.borrow_mut().as_mut() {
                draft.changes.insert(key.clone());
                if value.is_none() {
                    if let NameKey::Project(ProjectName::Binding(binding)) = key {
                        draft.bindings.remove(binding);
                    }
                    if let Some(binding) = parked_contract(key) {
                        draft.bindings.remove(&binding);
                    }
                }
                draft.stage(key.clone(), value);
                return Ok(());
            }
        }
        self.store_name(key, value.as_ref())
    }

    pub(super) fn cell_current_domain_key(&self, key: &NameKey, cell: &CellId) -> Result<NameKey> {
        // A parked publication is addressed by the key its domain gives now.
        if let NameKey::Project(ProjectName::Parked { key: exact, .. }) = key {
            return self.cell_current_domain_key(exact, cell);
        }
        if !matches!(
            key,
            NameKey::Metric {
                namespace: NameNamespace::Public(_),
                ..
            } | NameKey::Project(ProjectName::DisplayValue(_))
        ) {
            return Ok(key.clone());
        }
        let mut fetch = |id: &CellId| {
            Ok((
                self.cell_formula(id)?.ok_or("missing candidate formula")?,
                self.cell_result_required(id)?,
            ))
        };
        let (formula, value) = fetch(cell)?;
        let domain = crate::semantic_plan::domains::Domain::metric(&formula, &value, &mut fetch)?;
        match (key, domain) {
            (
                NameKey::Metric {
                    namespace, name, ..
                },
                Some(domain),
            ) => Ok(NameKey::metric(namespace.clone(), name, domain.key()?)),
            (NameKey::Project(ProjectName::DisplayValue(_)), Some(domain)) => {
                Ok(NameKey::Project(ProjectName::DisplayValue(domain.key()?)))
            }
            _ => Ok(key.clone()),
        }
    }

    pub(crate) fn cell_retarget_candidate(
        &self,
        key: &NameKey,
        module: &str,
        old: &CellId,
        new: &CellId,
    ) -> Result<bool> {
        let Some(mut candidate) = self
            .cell_get_name(key)?
            .filter(|value| &value.cell == old && owner(value) == module)
        else {
            return Ok(false);
        };
        candidate.cell = *new;
        // A parked publication follows the domain of its own cell.
        let (parked, exact) = match key {
            NameKey::Project(ProjectName::Parked { key: exact, .. }) => (true, (**exact).clone()),
            _ => (false, key.clone()),
        };
        let target = self.cell_current_domain_key(&exact, new)?;
        candidate.metadata.blocked_metric_key = None;
        if parked && target == exact {
            candidate.metadata.blocked_metric_key = Some(exact);
            self.set_name(key, Some(candidate))?;
            return Ok(true);
        }
        if target != *key {
            if parked {
                self.cell_remove_parked_diagnostics(key)?;
            }
            self.cell_delete_name(key)?;
            match self.cell_get_name(&target)? {
                None => self.cell_put_name(&target, &candidate)?,
                // Equal domains of one module: wait at the parked address,
                // like a cold build that publishes both (`cell_park_duplicate`).
                Some(holder) if owner(&holder) == owner(&candidate) => {
                    self.cell_park_duplicate(&target, &candidate, &holder)?
                }
                // Another module's publication is ordered by the names table.
                Some(_) => self.cell_put_name(&target, &candidate)?,
            }
            return Ok(true);
        }
        self.set_name(key, Some(candidate))?;
        Ok(true)
    }

    pub(crate) fn cell_remove_candidate(
        &self,
        key: &NameKey,
        module: &str,
        cell: &CellId,
    ) -> Result<()> {
        if self
            .cell_get_name(key)?
            .is_some_and(|value| value.cell == *cell && owner(&value) == module)
        {
            self.cell_delete_name(key)?;
        }
        Ok(())
    }

    pub(crate) fn cell_delete_name(&self, key: &NameKey) -> Result<()> {
        self.set_name(key, None)
    }

    fn store_name(&self, key: &NameKey, value: Option<&Name>) -> Result<()> {
        let previous = self.cell_saved_name(key)?;
        if canonical_key(&previous)? == canonical_key(&value)? {
            return Ok(());
        }
        let old = previous.as_ref();
        if let NameKey::Project(ProjectName::Binding(name)) = key {
            if value.is_none() {
                self.physical_remove(name)?;
            }
        }
        if let (None, Some(name)) = (value, parked_contract(key)) {
            self.physical_remove(&name)?;
        }
        if key.public_export() {
            if let Some(old) =
                old.filter(|old| value.is_none_or(|value| owner(value) != owner(old)))
            {
                self.remove_name_region(key, owner(old))?;
            }
            if let Some(value) = value {
                self.record_name_region(key, value)?;
            }
        }
        for (current, opposite, adding) in [(value, old, true), (old, value, false)] {
            if let Some(current) = current {
                let user = User::Name {
                    key: key.clone(),
                    declared_by: owner(current).into(),
                };
                for source in current.dependencies().filter(|source| {
                    opposite.is_none_or(|other| {
                        owner(current) != owner(other)
                            || !other.dependencies().any(|key| key == *source)
                    })
                }) {
                    self.cell_transition_user(&Input::Name(source.clone()), &user, adding)?;
                }
            }
        }
        // Add the new root before releasing the old one. It is the only root
        // reference in the users/refcount tables.
        for (current, opposite, adding) in [(value, old, true), (old, value, false)] {
            if let Some(current) = current.filter(|current| {
                opposite.is_none_or(|other| {
                    other.cell != current.cell || owner(other) != owner(current)
                })
            }) {
                if adding && self.cell_formula(&current.cell)?.is_none() {
                    return Err("name without a formula cell".into());
                }
                self.cell_transition_user(
                    &Input::Cell(current.cell),
                    &User::Name {
                        key: key.clone(),
                        declared_by: owner(current).into(),
                    },
                    adding,
                )?;
            }
        }
        let mut stored = value.cloned();
        if let Some(value) = stored.as_mut() {
            self.position_name_metadata(&mut value.metadata, true)?;
        }
        let data = stored.as_ref().map(codec::candidate).transpose()?;
        self.write(|tx| {
            if let NameKey::FileScope(path) = key {
                let mut table = tx
                    .open_table(FILE_SCOPES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                if let Some(data) = &data {
                    table.insert(path.as_str(), data.as_slice())
                } else {
                    table.remove(path.as_str())
                }
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            } else {
                let mut table = tx
                    .open_table(CELL_NAMES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let key = key.storage_key()?;
                if let Some(data) = &data {
                    table.insert(key.as_slice(), data.as_slice())
                } else {
                    table.remove(key.as_slice())
                }
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
            self.row_writes.set(self.row_writes.get() + 1);
            self.row_write_bytes
                .set(self.row_write_bytes.get() + data.as_ref().map_or(0, Vec::len) as u64);
            self.changed.set(true);
            Ok(())
        })
    }
    fn diagnostic_owner(&self, cell: &CellId, site: &DiagnosticSite) -> Result<NameOwner> {
        if let Some((module, factory)) = self.saved_name_context() {
            return Ok(NameOwner::new(module, factory));
        }
        // A graph-only diagnostic keeps the owner of its original site. An
        // unrelated name that shares the structural Cell cannot claim it.
        let mut owners = BTreeMap::new();
        for user in self.cell_users(cell)? {
            let User::Name { key, declared_by } = user else {
                continue;
            };
            let Some(candidate) = self.cell_get_name(&key)? else {
                continue;
            };
            if candidate.cell == *cell
                && owner(&candidate) == declared_by
                && (candidate.metadata.diagnostic() == Some(site)
                    || (site == &DiagnosticSite::from(site.location.clone())
                        && candidate.metadata.definition() == Some(&site.location)))
            {
                owners.insert(declared_by, candidate.metadata.owner_origin());
            }
        }
        if owners.len() != 1 {
            return Err(crate::CoreError::Internal(
                "error result has no unambiguous module owner".into(),
            ));
        }
        Ok(owners.pop_first().unwrap().1)
    }

    pub(super) fn cell_bind_error(
        &self,
        name: &str,
        cell: CellId,
        metadata: NameMetadata,
    ) -> Result<NameKey> {
        let key = NameKey::Diagnostic {
            module: metadata.owner().into(),
            name: name.into(),
        };
        self.cell_put_name(
            &key,
            &Name {
                source: None,
                cell,
                metadata,
            },
        )?;
        Ok(key)
    }

    pub(crate) fn cell_publish_error_at(
        &self,
        cell: &CellId,
        site: DiagnosticSite,
        origin: Option<NameOwner>,
        scope: &str,
        name: &str,
    ) -> Result<Option<NameKey>> {
        self.cell_publish_error_subject_at(
            cell,
            site,
            origin,
            DiagnosticSubject::Site {
                scope: scope.into(),
                name: name.into(),
            },
        )
    }

    pub(crate) fn cell_publish_error_subject_at(
        &self,
        cell: &CellId,
        site: DiagnosticSite,
        origin: Option<NameOwner>,
        subject: DiagnosticSubject,
    ) -> Result<Option<NameKey>> {
        if self.cell_error(cell)?.is_none() {
            return Ok(None);
        }
        let origin = match origin {
            Some(origin) => origin,
            None => self.diagnostic_owner(cell, &site)?,
        };
        let metadata = NameMetadata::diagnostic_name(origin, site, DiagnosticSubject::default());
        self.cell_publish_error(cell, &metadata, subject)
    }

    fn cell_dimension_construction(&self, key: &NameKey) -> Result<Option<DeclarationLocation>> {
        let mut key = key.clone();
        while let Some(binding) = self.cell_get_name(&key)? {
            if let Some(source) = binding.source {
                key = source;
            } else {
                return Ok(binding.metadata.construction().cloned());
            }
        }
        Ok(None)
    }

    /// A diagnostic is an ordinary Name user of the erroneous operation.
    /// Location and owner remain metadata; no error recipe or reverse index.
    pub(crate) fn cell_publish_error(
        &self,
        cell: &CellId,
        metadata: &NameMetadata,
        subject: DiagnosticSubject,
    ) -> Result<Option<NameKey>> {
        if matches!(metadata.provenance, NameProvenance::CallResult { .. }) {
            return Ok(None);
        }
        let Some(mut diagnostic) = metadata
            .diagnostic()
            .cloned()
            .or_else(|| metadata.definition().cloned().map(DiagnosticSite::from))
        else {
            return Ok(None);
        };
        let mut cycle_metrics = BTreeSet::new();
        let mut pending = vec![cell.clone()];
        let mut seen = BTreeSet::new();
        let Some(cause) = self.cell_error(cell)? else {
            return Ok(None);
        };
        // A nesting-depth error relates no cycle or base dimension, and its
        // cascade is as long as the chain: walking it per cell is quadratic.
        if cause.kind == crate::error::SemanticErrorKind::NestingDepth {
            pending.clear();
        }
        while let Some(input) = pending.pop() {
            if !seen.insert(input.clone()) {
                continue;
            }
            let formula = self
                .cell_formula(&input)?
                .ok_or("diagnostic without original formula")?;
            if let Some(condition) = formula.operation.condition() {
                if condition.message() == cause.as_str() {
                    cycle_metrics.extend(condition.metrics());
                }
            }
            if cause.kind == crate::error::SemanticErrorKind::InvalidBaseDimension
                && matches!(
                    formula.operation,
                    operation::Operation::Dimension { .. }
                        | operation::Operation::SourceField { .. }
                )
            {
                if let Some(Input::Cell(domain)) = formula.inputs.first() {
                    if let Some(Formula {
                        operation: operation::Operation::NamedValue { key, .. },
                        ..
                    }) = self.cell_formula(domain)?
                    {
                        if let Some(creation) = self.cell_dimension_construction(&key)? {
                            diagnostic.related = vec![creation.into()];
                        }
                    }
                }
            }
            for input in formula.inputs {
                if let Input::Cell(input) = input {
                    if matches!(self.cell_result_required(&input)?.value,crate::semantic_plan::values::Value::Error(ref input_cause) if input_cause==&cause)
                    {
                        pending.push(input);
                    }
                }
            }
        }
        let mut conflicts = Vec::new();
        let formula = self.cell_formula(cell)?.ok_or("error without a formula")?;
        if let Some(condition) = formula.operation.condition() {
            if let crate::semantic_plan::evaluation::SelectionCondition::RejectedNameConflict {
                conflicts: groups,
            } = condition
            {
                for group in groups {
                    for key in &group.bindings {
                        if let Some(binding) = self.cell_get_name(&key)? {
                            conflicts.extend(binding.metadata.related(Some(key.to_string())));
                        }
                    }
                }
            }
        }
        if !cycle_metrics.is_empty() {
            let mut places = Vec::new();
            if let DiagnosticSubject::Name(NameKey::Metric {
                namespace: NameNamespace::Public(namespace),
                name,
                ..
            }) = &subject
            {
                diagnostic.metric = Some(format!("{namespace}.{name}"));
            }
            for key in &cycle_metrics {
                for (binding, candidate) in self.cell_metric_family(&key.namespace, &key.name)? {
                    let domain = match binding.domain() {
                        Some(domain) => Some(domain.to_string()),
                        None => crate::semantic_plan::evaluation::Evaluator::metric_shape(
                            &candidate.cell,
                            |id| {
                                Ok((
                                    self.cell_formula(id)?
                                        .ok_or("missing diagnostic candidate")?,
                                    self.cell_result_required(id)?,
                                ))
                            },
                        )?
                        .map(|shape| shape.domain.hash())
                        .transpose()?,
                    };
                    let rejected = self
                        .cell_formula(&candidate.cell)?
                        .and_then(|formula| formula.operation.condition().cloned())
                        .is_some_and(|condition| condition.metrics().contains(key));
                    if !rejected && domain.as_ref() != Some(&key.domain) {
                        continue;
                    }
                    places.extend(
                        candidate
                            .metadata
                            .related(Some(format!("{}.{}", key.namespace, key.name))),
                    );
                }
            }
            diagnostic.related = places;
        }
        if let operation::Operation::MetricFamily { key, groups } = &formula.operation {
            let origins = if let Some(groups) = groups {
                match &cause.kind {
                    crate::error::SemanticErrorKind::MetricFamily(name) => {
                        groups.get(name).cloned().unwrap_or_default()
                    }
                    _ => Vec::new(),
                }
            } else {
                self.cell_selector_bindings(key)?
                    .iter()
                    .map(|binding| binding.key.clone())
                    .collect()
            };
            for origin in origins {
                if let Some(candidate) = self.cell_get_name(&origin)? {
                    conflicts.extend(candidate.metadata.related(Some(origin.to_string())));
                }
            }
        }
        if !conflicts.is_empty() {
            for input in &formula.inputs {
                if let Input::Name(key) = input {
                    if matches!(key, NameKey::FileScope(_)) {
                        if let Some(scope) = self.cell_get_name(key)? {
                            for import in scope.metadata.imports() {
                                conflicts.extend(import.definition.clone().map(|location| {
                                    RelatedLocation {
                                        location,
                                        name: Some(format!("tq.use({})", import.namespace)),
                                    }
                                }));
                            }
                        }
                    } else if matches!(key, NameKey::Include { .. }) {
                        if let Some(include) = self.cell_get_name(key)? {
                            conflicts.extend(include.metadata.related(None));
                        }
                    }
                }
            }
        }
        if !conflicts.is_empty() {
            diagnostic.related = conflicts;
        }
        let key = format!(
            "{}:{:x}",
            cell.to_string(),
            Sha256::digest(canonical_key(&diagnostic)?)
        );
        let metadata = NameMetadata::diagnostic_name(metadata.owner_origin(), diagnostic, subject);
        self.cell_bind_error(&key, *cell, metadata).map(Some)
    }

    pub(crate) fn cell_diagnostic_names(
        &self,
        module: Option<&str>,
    ) -> Result<Vec<(NameKey, Name)>> {
        self.cell_name_prefix(&NameKey::diagnostic_prefix(module))
    }

    pub(crate) fn cell_call_outputs(&self, call: &str) -> Result<Vec<(NameKey, Name)>> {
        self.cell_name_prefix(&NameKey::call_output_prefix(call))
    }

    pub(crate) fn cell_error_message(&self, binding: &Name) -> Result<String> {
        match self.cell_result_required(&binding.cell)?.value {
            crate::semantic_plan::values::Value::Error(cause) => Ok(cause.into_message()),
            _ => Err("error name without an error result".into()),
        }
    }

    pub(crate) fn cell_errors(&self, path: Option<&str>) -> Result<Vec<CellDiagnostic>> {
        let names = self.cell_diagnostic_names(None)?;
        // A file reports one cause once, at the diagnosed operation where it
        // originates. Dependent expression sites carry the same Error value.
        // A published name keeps its own diagnostic for an error of its own
        // formula; a name on a domain failed in the same file does not.
        let mut reported = BTreeMap::<_, BTreeSet<_>>::new();
        // A failed module reports its own cause; readers of its publications
        // in any file inherit it without a diagnostic of their own.
        let mut failures = BTreeSet::new();
        for (_, binding) in &names {
            if let Some(site) = binding.metadata.diagnostic() {
                reported
                    .entry(site.location.path.clone())
                    .or_default()
                    .insert(binding.cell);
                if site.code == Some(DiagnosticCode::ModuleFailure) {
                    failures.insert(binding.cell);
                }
            }
        }
        for cells in reported.values_mut() {
            cells.extend(failures.iter().copied());
        }
        let mut shown = Vec::new();
        // Unnamed lookups shown in each file.
        let mut shown_lookups = BTreeMap::<_, BTreeSet<_>>::new();
        for (_, binding) in &names {
            let Some(site) = binding.metadata.diagnostic().cloned() else {
                continue;
            };
            if path.is_some_and(|path| site.location.path != path) {
                continue;
            }
            // A table built over a failed column repeats that column's cause.
            let table = matches!(
                self.cell_formula(&binding.cell)?
                    .map(|formula| formula.operation),
                Some(operation::Operation::ImplementationRepresentation { .. })
            );
            let named = !table
                && matches!(
                    binding.metadata.diagnostic_subject(),
                    Some(DiagnosticSubject::Name(_))
                );
            if (!named || self.cell_domain_failed(&binding.cell)?)
                && self
                    .cell_inherits_reported_error(&binding.cell, &reported[&site.location.path])?
            {
                continue;
            }
            if !named {
                shown_lookups
                    .entry(site.location.path.clone())
                    .or_default()
                    .insert(binding.cell);
            }
            shown.push((named, site, binding));
        }
        let mut diagnostics = BTreeSet::new();
        for (named, site, binding) in shown {
            // A publication whose formula inherits the error of a lookup
            // shown in the same file repeats that cause. A labelled cycle
            // member keeps its own diagnostic.
            if named && site.metric.is_none() {
                if let Some(lookups) = shown_lookups.get(&site.location.path) {
                    if self.cell_inherits_reported_error(&binding.cell, lookups)? {
                        continue;
                    }
                }
            }
            diagnostics.insert(CellDiagnostic {
                site,
                message: self.cell_error_message(binding)?,
            });
        }
        // A cycle lookup and its rejected declaration can report the same
        // cause, related locations and site. Keep the named occurrence.
        let labelled = diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.site.metric.is_some())
            .cloned()
            .map(|mut diagnostic| {
                diagnostic.site.metric = None;
                diagnostic
            })
            .collect::<BTreeSet<_>>();
        diagnostics.retain(|row| row.site.metric.is_some() || !labelled.contains(row));
        Ok(diagnostics.into_iter().collect())
    }

    /// Whether a declaration's Error is the Error of its declaration domain,
    /// directly or through the family validation of such a declaration.
    fn cell_domain_failed(&self, cell: &CellId) -> Result<bool> {
        use crate::semantic_plan::values::Value;
        let Value::Error(cause) = self.cell_result_required(cell)?.value else {
            return Ok(false);
        };
        let Some(formula) = self.cell_formula(cell)? else {
            return Ok(false);
        };
        let failed = |input: &CellId| -> Result<bool> {
            Ok(self.cell_result(input)?.is_some_and(
                |result| matches!(result.value, Value::Error(ref input) if input == &cause),
            ))
        };
        match formula.operation {
            operation::Operation::Formula { .. }
            | operation::Operation::SourceField { .. }
            | operation::Operation::DisplayFormula => match formula.inputs.first() {
                Some(Input::Cell(domain)) => failed(domain),
                _ => Ok(false),
            },
            operation::Operation::MetricFamily { .. } => {
                for input in &formula.inputs {
                    if let Input::Cell(candidate) = input {
                        if failed(candidate)? && self.cell_domain_failed(candidate)? {
                            return Ok(true);
                        }
                    }
                }
                Ok(false)
            }
            _ => Ok(false),
        }
    }

    /// Whether the Error of `cell` reaches another reported cell through
    /// inputs with the same cause. A collected input without a formula ends
    /// that path; it cannot fail the whole report.
    fn cell_inherits_reported_error(
        &self,
        cell: &CellId,
        reported: &BTreeSet<CellId>,
    ) -> Result<bool> {
        use crate::semantic_plan::values::Value;
        let Value::Error(cause) = self.cell_result_required(cell)?.value else {
            return Ok(false);
        };
        let mut pending = vec![*cell];
        let mut seen = BTreeSet::new();
        while let Some(input) = pending.pop() {
            if !seen.insert(input) {
                continue;
            }
            if input != *cell && reported.contains(&input) {
                return Ok(true);
            }
            let Some(formula) = self.cell_formula(&input)? else {
                continue;
            };
            for dependency in formula.inputs {
                // A checked object name leads to its current candidate, as
                // the selection that read it did. Metric names are not
                // followed: a selected metric is already a Cell input.
                let ids = match dependency {
                    Input::Cell(id) => vec![id],
                    Input::Name(key @ NameKey::Object { .. }) => self
                        .cell_selector_bindings(&key)?
                        .into_iter()
                        .map(|binding| binding.cell)
                        .collect(),
                    Input::Name(_) => Vec::new(),
                };
                for id in ids {
                    match self.cell_result(&id)?.map(|result| result.value) {
                        Some(Value::Error(ref prev)) if prev == &cause => pending.push(id),
                        // A selected view lists its member cells in its value.
                        Some(Value::Composition { members, .. }) => {
                            for (_, member) in members {
                                if self.cell_result(&member)?.is_some_and(|result| {
                                    matches!(result.value, Value::Error(ref prev) if prev == &cause)
                                }) {
                                    pending.push(member);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        Ok(false)
    }

    /// Read an exact key or its typed range through the same names table.
    pub(crate) fn cell_selector_bindings(
        &self,
        key: &NameKey,
    ) -> Result<Vec<crate::semantic_plan::evaluation::NameBinding>> {
        use crate::semantic_plan::evaluation::NameBinding;
        let rows = match key {
            NameKey::MetricFamily { namespace, name } => {
                self.cell_metric_family(namespace, name)?
            }
            NameKey::NamespaceMembers { namespace } => self.cell_namespace_members(namespace)?,
            NameKey::NamespaceObjects { namespace } => {
                self.cell_name_prefix(&NameKey::object_prefix(namespace))?
            }
            _ => self
                .cell_get_name(key)?
                .map(|value| (key.clone(), value))
                .into_iter()
                .collect(),
        };
        Ok(rows
            .into_iter()
            .map(|(key, value)| NameBinding {
                key,
                cell: value.cell,
                source: value.source,
            })
            .collect())
    }

    fn cell_metric_family(
        &self,
        namespace: &NameNamespace,
        name: &str,
    ) -> Result<Vec<(NameKey, Name)>> {
        self.cell_name_prefix(&NameKey::metric_prefix(namespace, name))
    }

    pub(crate) fn cell_namespace_members(
        &self,
        namespace: &NameNamespace,
    ) -> Result<Vec<(NameKey, Name)>> {
        self.cell_name_prefix(&NameKey::namespace_prefix(namespace))
    }

    /// Every `from` declaration.
    pub(crate) fn all_recovery_names(&self) -> Result<Vec<(NameKey, Name)>> {
        self.cell_name_prefix(&[7])
    }

    pub(crate) fn recovery_names(&self, source: &str) -> Result<Vec<(NameKey, Name)>> {
        self.cell_name_prefix(&NameKey::recovery_prefix(source))
    }

    fn cell_name_prefix(&self, prefix: &[u8]) -> Result<Vec<(NameKey, Name)>> {
        let mut next = prefix.to_vec();
        while next.last() == Some(&255) {
            next.pop();
        }
        if let Some(end) = next.last_mut() {
            *end += 1;
        }
        let lower = std::ops::Bound::Included(prefix);
        let upper = if next.is_empty() {
            std::ops::Bound::Unbounded
        } else {
            std::ops::Bound::Excluded(next.as_slice())
        };
        let mut names = read!(self, tx, {
            let table = tx
                .open_table(CELL_NAMES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut names = BTreeMap::new();
            for row in table
                .range::<&[u8]>((lower, upper))
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let (key, data) = row.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let key = NameKey::read_storage_key(key.value())?;
                let mut value = codec::read_candidate(data.value())?;
                self.position_name_metadata(&mut value.metadata, false)?;
                names.insert(key, value);
            }
            // File scopes have one path-keyed row. They appear here only in
            // the full inventory and in production are looked up directly.
            if prefix.is_empty() {
                let table = tx
                    .open_table(FILE_SCOPES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                for row in table
                    .iter()
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    let (path, data) = row.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    let mut value = codec::read_candidate(data.value())?;
                    self.position_name_metadata(&mut value.metadata, false)?;
                    names.insert(NameKey::FileScope(path.value().into()), value);
                }
            }
            Ok(names)
        })?;
        if let Some(draft) = self.name_draft.borrow().as_ref() {
            for (key, value) in draft.staged_with_prefix(prefix) {
                if let Some(value) = value {
                    names.insert(key.clone(), value.clone());
                } else {
                    names.remove(key);
                }
            }
        }
        Ok(names
            .into_iter()
            .filter(|(key, value)| !self.cell_declaration_retiring(owner(value), key))
            .collect())
    }

    pub(in crate::storage) fn cell_namespace_functions(&self) -> Result<Vec<(NameKey, Name)>> {
        let mut functions = read!(self, tx, {
            let table = tx
                .open_table(CELL_NAMES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut functions = BTreeMap::new();
            for row in table
                .range::<&[u8]>(NameNamespace::public_storage_range())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let (key, data) = row.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let key = NameKey::read_storage_key(key.value())?;
                if matches!(key, NameKey::Object { .. }) {
                    let value = codec::read_candidate(data.value())?;
                    if value.metadata.is_function() {
                        functions.insert(key, value);
                    }
                }
            }
            Ok(functions)
        })?;
        if let Some(draft) = self.name_draft.borrow().as_ref() {
            for (key, value) in &draft.names {
                if matches!(
                    key,
                    NameKey::Object {
                        namespace: NameNamespace::Public(_),
                        ..
                    }
                ) {
                    if let Some(value) = value.as_ref().filter(|value| value.metadata.is_function())
                    {
                        functions.insert(key.clone(), value.clone());
                    } else {
                        functions.remove(key);
                    }
                }
            }
        }
        Ok(functions.into_iter().collect())
    }

    pub(crate) fn cell_names(&self) -> Result<Vec<(NameKey, Name)>> {
        self.cell_name_prefix(&[])
    }

    /// The current binding of `key`. A declaration that its module is
    /// replacing and has not declared again in this execution is not
    /// current: the re-executed module reads what a cold build would.
    pub(crate) fn cell_get_name(&self, key: &NameKey) -> Result<Option<Name>> {
        Ok(self
            .cell_stored_name(key)?
            .filter(|value| !self.cell_declaration_retiring(owner(value), key)))
    }

    pub(crate) fn cell_stored_name(&self, key: &NameKey) -> Result<Option<Name>> {
        if !key.builtin() {
            if let Some(value) = self
                .name_draft
                .borrow()
                .as_ref()
                .and_then(|draft| draft.names.get(key))
            {
                return Ok(value.clone());
            }
        }
        self.cell_saved_name(key)
    }

    pub(in crate::storage) fn cell_saved_name(&self, key: &NameKey) -> Result<Option<Name>> {
        let mut value = read!(self, tx, {
            if let NameKey::FileScope(path) = key {
                tx.open_table(FILE_SCOPES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .get(path.as_str())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|data| codec::read_candidate(data.value()))
                    .transpose()
            } else {
                tx.open_table(CELL_NAMES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .get(key.storage_key()?.as_slice())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|data| codec::read_candidate(data.value()))
                    .transpose()
            }
        })?;
        if let Some(value) = &mut value {
            self.position_name_metadata(&mut value.metadata, false)?;
        }
        Ok(value)
    }
}

#[cfg(test)]
mod saved_wave_tests {
    use super::*;
    #[test]
    fn errors_outside_execution_use_the_matching_candidate_owner_never_a_filepath() {
        let store = Store::memory().unwrap();
        let cell = store
            .cell_put(&Formula {
                operation: crate::storage::cell_operation::Operation::Error("cause".into()),
                inputs: vec![],
            })
            .unwrap();
        store
            .cell_complete(&cell, &super::test_result(json!({"error":"cause"})))
            .unwrap();
        for (module, path) in [("owner", "/owner.lua"), ("unrelated", "/other.lua")] {
            store
                .cell_bind(
                    "shared",
                    module,
                    &Name {
                        source: None,
                        cell: cell.clone(),
                        metadata: NameMetadata::fixture(
                            module,
                            Some(DeclarationLocation {
                                path: path.into(),
                                line: 3,
                            }),
                            None,
                        ),
                    },
                )
                .unwrap();
        }
        store
            .cell_publish_error_at(
                &cell,
                DeclarationLocation {
                    path: "/owner.lua".into(),
                    line: 3,
                }
                .into(),
                None,
                "",
                "cause",
            )
            .unwrap();
        let errors = store.cell_diagnostic_names(Some("owner")).unwrap();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].1.metadata.owner(), "owner");
        assert!(store
            .cell_diagnostic_names(Some("unrelated"))
            .unwrap()
            .is_empty());
        assert!(store
            .cell_diagnostic_names(Some("/owner.lua"))
            .unwrap()
            .is_empty());
        let error = store
            .cell_publish_error_at(
                &cell,
                DeclarationLocation {
                    path: "/absent.lua".into(),
                    line: 1,
                }
                .into(),
                None,
                "",
                "orphan",
            )
            .unwrap_err();
        assert!(matches!(error, crate::CoreError::Internal(_)), "{error}");
        assert!(store
            .cell_diagnostic_names(Some("/absent.lua"))
            .unwrap()
            .is_empty());
        let error = store.name_owner(None).unwrap_err();
        assert!(matches!(error, crate::CoreError::Internal(_)), "{error}");
        store
            .cell_bind(
                "shared",
                "ambiguous",
                &Name {
                    source: None,
                    cell: cell.clone(),
                    metadata: NameMetadata::fixture(
                        "another",
                        Some(DeclarationLocation {
                            path: "/owner.lua".into(),
                            line: 3,
                        }),
                        None,
                    ),
                },
            )
            .unwrap();
        let error = store
            .cell_publish_error_at(
                &cell,
                DeclarationLocation {
                    path: "/owner.lua".into(),
                    line: 3,
                }
                .into(),
                None,
                "",
                "ambiguous",
            )
            .unwrap_err();
        assert!(matches!(error, crate::CoreError::Internal(_)), "{error}");
    }
    fn module(store: &Store, name: &str) {
        store
            .save_module(&crate::storage::modules::ModuleRecord {
                name: name.into(),
                path: format!("/{name}.lua"),
                code: "test".into(),
                exports: vec![],
                requires: vec![],
                conservative: vec![],
                ..Default::default()
            })
            .unwrap();
    }

    #[test]
    fn executing_a_module_replaces_all_its_errors_and_preserves_other_modules() {
        let store = Store::memory().unwrap();
        let cell = store
            .cell_put(&Formula {
                operation: crate::storage::cell_operation::Operation::Error(
                    "original cause".into(),
                ),
                inputs: vec![],
            })
            .unwrap();
        store
            .cell_complete(
                &cell,
                &super::test_result(json!({"error":"original cause"})),
            )
            .unwrap();
        let diagnostic = |module| {
            NameMetadata::diagnostic_name(
                NameOwner::from_module(module),
                DeclarationLocation {
                    path: "shared.lua".into(),
                    line: 1,
                }
                .into(),
                DiagnosticSubject::Site {
                    scope: "Item".into(),
                    name: "broken".into(),
                },
            )
        };
        store.saved_names_begin("entry").unwrap();
        for module in ["a", "b"] {
            store.saved_name_scope(module, false, true).unwrap();
            store
                .cell_bind_error("first", cell, diagnostic(module))
                .unwrap();
            store
                .cell_bind_error("second", cell, diagnostic(module))
                .unwrap();
        }
        // The factory of a module executed earlier in this same wave must
        // retain errors already produced by that module body.
        store.saved_name_scope("a", true, true).unwrap();
        assert_eq!(store.cell_diagnostic_names(Some("a")).unwrap().len(), 2);
        store.saved_names_end();
        store.cell_names_finish().unwrap();
        store.commit().unwrap();
        store.start_command().unwrap();
        store.saved_names_begin("entry").unwrap();
        store.saved_name_scope("a", true, true).unwrap();
        assert!(store.cell_diagnostic_names(Some("a")).unwrap().is_empty());
        assert_eq!(store.cell_diagnostic_names(Some("b")).unwrap().len(), 2);
        assert_eq!(
            Some(
                store
                    .cell_error_message(&store.cell_diagnostic_names(Some("b")).unwrap()[0].1)
                    .unwrap()
            )
            .as_deref(),
            Some("original cause")
        );
        store
            .cell_bind_error("replacement", cell, diagnostic("a"))
            .unwrap();
        store.saved_names_end();
        store.cell_names_finish().unwrap();
        store.commit().unwrap();
        store.start_command().unwrap();
        assert_eq!(store.cell_diagnostic_names(Some("a")).unwrap().len(), 1);
        assert!(store
            .cell_get_name(&crate::storage::CellNameKey::Diagnostic {
                module: "a".into(),
                name: "replacement".into()
            })
            .unwrap()
            .is_some());
        assert_eq!(store.cell_diagnostic_names(Some("b")).unwrap().len(), 2);
    }
    #[test]
    fn saved_wave_ownership_preserves_other_modules_and_new_top_level_names() {
        let store = Store::memory().unwrap();
        let cell = store
            .cell_put(&Formula {
                operation: crate::storage::cell_operation::Operation::Literal(
                    crate::storage::cell_operation::Datum::Integer(1),
                ),
                inputs: vec![],
            })
            .unwrap();
        let value = Name {
            source: None,
            cell: cell.clone(),
            metadata: NameMetadata::fixture(
                "fixture",
                Some(DeclarationLocation {
                    path: "shared_helper.lua".into(),
                    line: 1,
                }),
                None,
            ),
        };
        for name in ["a", "b"] {
            if store.module_definition(name).unwrap().is_none() {
                module(&store, name);
            }
        }
        store.saved_names_begin("entry").unwrap();
        store.saved_name_scope("a", false, true).unwrap();
        store.cell_bind("shared", "a_old", &value).unwrap();
        store.saved_name_scope("b", false, true).unwrap();
        store.cell_bind("shared", "b", &value).unwrap();
        store.saved_name_scope("a", true, true).unwrap();
        store.cell_bind("shared", "a_factory_old", &value).unwrap();
        store.saved_names_end();
        store.cell_names_finish().unwrap();
        store.commit().unwrap();
        store.start_command().unwrap();
        store.saved_names_begin("entry").unwrap();
        store.saved_name_scope("a", false, true).unwrap();
        store.cell_bind("shared", "a_top", &value).unwrap();
        store.saved_name_scope("a", true, true).unwrap();
        store.cell_bind("shared", "a_factory_new", &value).unwrap();
        assert!(store.cell_name("shared", "a_top").unwrap().is_some());
        // Declarations not repeated by the running module are not current.
        assert!(store.cell_name("shared", "a_old").unwrap().is_none());
        assert!(store
            .cell_name("shared", "a_factory_old")
            .unwrap()
            .is_none());
        store.saved_name_scope_finish("a", false).unwrap();
        store.saved_name_scope_finish("a", true).unwrap();
        assert!(store.cell_name("shared", "a_old").unwrap().is_none());
        assert!(store
            .cell_name("shared", "a_factory_old")
            .unwrap()
            .is_none());
        assert_eq!(
            store
                .cell_name("shared", "b")
                .unwrap()
                .unwrap()
                .metadata
                .owner(),
            "b"
        );
        store.saved_name_failure("a", true).unwrap();
        store.abort_unit_names();
        assert!(store
            .cell_name("shared", "a_factory_new")
            .unwrap()
            .is_none());
        assert!(store.cell_name("shared", "a_top").unwrap().is_some());
        assert!(store.cell_name("shared", "b").unwrap().is_some());
        store.saved_names_end();
        store.cell_names_finish().unwrap();
        store.commit().unwrap();
        store.start_command().unwrap();
        assert_eq!(store.cell_name("shared", "b").unwrap().unwrap().cell, cell);
        assert!(store.cell_name("shared", "a_old").unwrap().is_none());
    }
}

#[cfg(test)]
mod side_effect_exports_tests {
    use super::*;
    #[test]
    fn a_return_true_module_exports_and_releases_its_side_effect_names() {
        let db = Store::memory().unwrap();
        db.save_module(&crate::storage::modules::ModuleRecord {
            name: "consumer".into(),
            path: "/consumer.lua".into(),
            code: "test".into(),
            exports: vec![],
            requires: vec![],
            output: Some(crate::lua_boundary::ModuleOutput::Literal(
                crate::datum::Datum::Boolean(true),
            )),
            conservative: vec![],
            ..Default::default()
        })
        .unwrap();
        let cell = db
            .cell_put(&Formula {
                operation: crate::storage::cell_operation::Operation::Literal(
                    crate::storage::cell_operation::Datum::Integer(1),
                ),
                inputs: vec![],
            })
            .unwrap();
        db.cell_complete(&cell, &super::test_result(json!(1)))
            .unwrap();
        db.saved_names_begin("entry").unwrap();
        db.saved_name_scope("consumer", false, true).unwrap();
        db.cell_bind(
            "Item",
            "total",
            &Name {
                source: None,
                cell: cell.clone(),
                metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
            },
        )
        .unwrap();
        db.cell_names_finish().unwrap();
        db.saved_names_end();
        assert_eq!(
            db.module_export_names("consumer").unwrap(),
            vec![NameKey::object("Item", "total")]
        );
        db.commit().unwrap();
        db.begin().unwrap();
        db.saved_names_begin("entry").unwrap();
        db.saved_name_scope("consumer", false, true).unwrap();
        db.cell_names_finish().unwrap();
        db.saved_names_end();
        assert!(db.cell_name("Item", "total").unwrap().is_none());
        assert!(db.module_export_names("consumer").unwrap().is_empty());
        db.cell_collect_garbage().unwrap();
        assert!(db.cell_result(&cell).unwrap().is_none());
    }
}

impl Store {
    pub(crate) fn cell_local_dimension(
        &self,
        path: &str,
        constructor_line: u64,
        before_line: u64,
    ) -> Result<Option<CellId>> {
        let path = self.canonical_file_path(path);
        let rows = self.cell_name_prefix(&NameKey::local_dimension_prefix(&path))?;
        let mut latest = 0;
        let mut candidates = BTreeSet::new();
        for (_, value) in rows {
            let Some(construction) = value.metadata.construction() else {
                continue;
            };
            if construction.line != constructor_line {
                continue;
            }
            let Some(location) = value.metadata.definition() else {
                continue;
            };
            if location.line < latest || location.line > before_line {
                continue;
            }
            if location.line > latest {
                latest = location.line;
                candidates.clear();
            }
            candidates.insert(value.cell);
        }
        Ok((candidates.len() == 1).then(|| *candidates.first().unwrap()))
    }
}
