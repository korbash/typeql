//! One mutable candidate at each exact address. Draft rows use the same keys.
use super::index::{NameIndex, RecoverySelector};
use super::*;
use crate::semantic_plan::{identity::NominalDeclKey, values::StaticType};
use crate::storage::bindings::{BindingKind, Contract, PhysicalBinding};
use crate::storage::cell_operation::Operation;
#[cfg(test)]
use serde_json::json;
use std::collections::BTreeMap;

fn owner(name: &Name) -> &str {
    name.metadata.owner()
}

pub(super) fn table_publication(entry: &Name) -> bool {
    matches!(
        entry.metadata.provenance,
        NameProvenance::PhysicalBinding {
            kind: BindingKind::Table | BindingKind::Catalog,
            ..
        }
    )
}

/// Names of one physical binding. Table bindings are keyed by the published
/// object, so two modules publishing one table share these keys.
fn binding_member(key: &NameKey) -> bool {
    matches!(
        key,
        NameKey::Project(
            ProjectName::Binding(_)
                | ProjectName::BindingInput { .. }
                | ProjectName::WriterCandidate { .. }
                | ProjectName::ArrivalCandidate { .. }
        )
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
    cycle_visits: crate::semantic_plan::evaluation::CycleVisits,
    retiring: BTreeMap<(String, bool), BTreeSet<NameKey>>,
    modules_replaced: std::collections::HashSet<String>,
    factories_replaced: std::collections::HashSet<String>,
    names: NameIndex,
    bindings: BTreeMap<String, PhysicalBinding>,
    exports: BTreeMap<String, BTreeSet<NameKey>>,
    changes: BTreeSet<NameKey>,
    selection_changes: BTreeSet<NameKey>,
    // Capture both sides before draft roots are flushed and old cells collected.
    catalog_changes: BTreeMap<Option<NominalDeclKey>, BTreeSet<String>>,
}

impl Store {
    fn draft(&self) -> Option<std::cell::Ref<'_, Draft>> {
        std::cell::Ref::filter_map(self.rebuilding()?.name_draft.borrow(), Option::as_ref).ok()
    }

    pub(in crate::storage) fn load_names(&self) -> Result<()> {
        let names = read!(self, tx, {
            let mut names = NameIndex::default();
            let table = tx.open_table(CELL_NAMES).map_err(storage_error)?;
            for row in table.iter().map_err(storage_error)? {
                let (key, data) = row.map_err(storage_error)?;
                let key = NameKey::read_storage_key(key.value())?;
                let name = codec::read_candidate(data.value())?;
                let root = self.name_root(&key, &name);
                let visible = self.visible_namespace_member(&key, &name);
                let recovery = self.recovery_selector(&key, &name)?;
                names.set(key, Some(name), root, visible, recovery);
            }
            let table = tx.open_table(FILE_SCOPES).map_err(storage_error)?;
            for row in table.iter().map_err(storage_error)? {
                let (path, data) = row.map_err(storage_error)?;
                let key = NameKey::FileScope(path.value().into());
                names.set(
                    key,
                    Some(codec::read_candidate(data.value())?),
                    None,
                    false,
                    None,
                );
            }
            Ok(names)
        })?;
        let sdk = self.index_sdk_types(&names);
        let mut revision = self.revision_index.borrow_mut();
        revision.names = names;
        revision.sdk_types = sdk;
        Ok(())
    }

    pub(crate) fn sdk_types(&self) -> std::cell::Ref<'_, crate::temporal::Types> {
        std::cell::Ref::map(self.revision_index.borrow(), |index| &index.sdk_types)
    }

    fn index_sdk_types(&self, names: &NameIndex) -> crate::temporal::Types {
        use crate::semantic_plan::{
            identity::{BaseIdentity, BuiltinKind},
            Type,
        };
        let mut types = [
            BuiltinKind::String,
            BuiltinKind::Number,
            BuiltinKind::Bool,
            BuiltinKind::Null,
            BuiltinKind::Unit,
            BuiltinKind::Time,
            BuiltinKind::TimeOfDay,
            BuiltinKind::Duration,
            BuiltinKind::CalendarDuration,
            BuiltinKind::Record,
        ]
        .into_iter()
        .map(|kind| {
            (
                kind.name().to_owned(),
                Type::Base(BaseIdentity::Builtin(kind)),
            )
        })
        .collect::<crate::temporal::Types>();
        for (key, name) in names.with_prefix(&NameKey::namespace_prefix(&"@sdk".into())) {
            if let Some(cell) = name.as_ref().and_then(|name| self.cell(&name.cell)) {
                if let (Some((_, name)), StaticType::Set(dtype)) =
                    (key.member(), &cell.result.r#type)
                {
                    types.insert(name.to_owned(), dtype.clone());
                }
            }
        }
        types
    }

    fn name_root(&self, key: &NameKey, name: &Name) -> Option<NominalDeclKey> {
        match key {
            NameKey::Metric { .. } => self.metric_root(&name.cell),
            NameKey::Project(ProjectName::Binding(_) | ProjectName::Recovery { .. }) => {
                let root = self.cell(&name.cell)?;
                let target = match root.formula.operation {
                    Operation::ImplementationRepresentation { .. }
                    | Operation::ImplementationWriter(_) => root.formula.inputs.get(1),
                    Operation::ImplementationRecovery { .. } => root.formula.inputs.first(),
                    _ => None,
                };
                let target = match target {
                    Some(Input::Cell(id)) => self.cell(id)?,
                    _ => root,
                };
                match &target.result.r#type {
                    StaticType::Set(dtype) => dtype.nominal_root().cloned(),
                    _ => None,
                }
            }
            NameKey::Project(ProjectName::DisplayValue(_)) => {
                let cell = self.cell(&name.cell)?;
                let Some(Input::Cell(receiver)) = cell.formula.inputs.first() else {
                    return None;
                };
                match &self.cell(receiver)?.result.r#type {
                    StaticType::Set(dtype) => dtype.nominal_root().cloned(),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn metric_root(&self, cell: &CellId) -> Option<NominalDeclKey> {
        // An explicitly declared receiver can give the root even when the
        // metric body failed. Keep such failures in their own root bucket.
        crate::semantic_plan::domains::Domain::metric_cell(cell, &mut self.fetch())
            .ok()
            .flatten()?
            .declared_root()
            .cloned()
    }

    fn visible_namespace_member(&self, key: &NameKey, name: &Name) -> bool {
        match key {
            NameKey::Metric { .. } | NameKey::Include { .. } => true,
            NameKey::Object { .. } => self.cell(&name.cell).is_some_and(|cell| {
                matches!(
                    cell.result.r#type,
                    StaticType::Metric(_) | StaticType::Error
                )
            }),
            _ => false,
        }
    }

    pub(crate) fn swap_draft_visits(
        &self,
        visits: &mut crate::semantic_plan::evaluation::CycleVisits,
    ) {
        let Some(wave) = self.rebuilding() else {
            return;
        };
        if let Some(draft) = wave.name_draft.borrow_mut().as_mut() {
            std::mem::swap(&mut draft.cycle_visits, visits);
        }
    }

    // Only the cycle checker reuses reachability during a request. Its
    // searches watch exact keys and ranges, including unsuccessful reads.
    pub(crate) fn cycle_epoch(&self) -> u64 {
        self.rebuilding()
            .map_or(0, |wave| wave.name_revisions.borrow().epoch)
    }

    pub(crate) fn watch_cycle_name(&self, key: &NameKey) -> u64 {
        let Some(wave) = self.rebuilding() else {
            return 0;
        };
        let mut revisions = wave.name_revisions.borrow_mut();
        if let Some(revision) = revisions.watched.get(key) {
            return *revision;
        }
        let epoch = revisions.epoch;
        revisions.watched.insert(key.clone(), epoch);
        epoch
    }

    fn names_changed(&self, key: &NameKey) {
        // A diagnostic is not a candidate or an alias in the name graph.
        if !matches!(key, NameKey::Diagnostic { .. }) {
            let Some(wave) = self.rebuilding() else {
                return;
            };
            let mut revisions = wave.name_revisions.borrow_mut();
            if revisions.watched.is_empty() {
                return;
            }
            // An unobserved publication cannot change a previously selected
            // edge. A watched change may affect transitive callers, so retire
            // all name-dependent DFS marks but only the affected edge lists.
            let next = revisions.epoch.wrapping_add(1);
            let mut invalidate = |address: &NameKey| {
                if let Some(revision) = revisions.watched.get_mut(address) {
                    *revision = next;
                    revisions.epoch = next;
                }
            };
            invalidate(key);
            for range in key.subscriptions() {
                invalidate(&range);
            }
        }
    }

    fn stage_name(&self, draft: &mut Draft, key: NameKey, value: Option<Name>) -> Result<()> {
        let root = value.as_ref().and_then(|value| self.name_root(&key, value));
        let visible = value
            .as_ref()
            .is_some_and(|name| self.visible_namespace_member(&key, name));
        let recovery = value
            .as_ref()
            .map(|name| self.recovery_selector(&key, name))
            .transpose()?
            .flatten();
        if let NameKey::Project(ProjectName::Binding(binding)) = &key {
            if value
                .as_ref()
                .and_then(|name| self.forwarded_target(name))
                .is_some()
            {
                draft.bindings.remove(binding);
            }
            let previous = draft
                .names
                .get(&key)
                .cloned()
                .unwrap_or_else(|| self.saved_name(&key));
            for entry in previous.iter().chain(value.iter()) {
                if table_publication(entry) {
                    draft
                        .catalog_changes
                        .entry(self.name_root(&key, entry))
                        .or_default()
                        .insert(binding.clone());
                }
            }
        }
        self.names_changed(&key);
        draft.names.set(key, value, root, visible, recovery);
        Ok(())
    }

    pub(crate) fn saved_name_context(&self) -> Option<(String, bool)> {
        self.rebuilding()?.saved_name_owner.borrow().clone()
    }

    pub(crate) fn cell_declaration_retiring(&self, module: &str, key: &NameKey) -> bool {
        self.cell_name_in_replacement(module, key)
    }

    pub(in crate::storage) fn cell_emitted_in_draft(&self, module: &str, key: &NameKey) -> bool {
        self.draft().is_some_and(|draft| {
            draft.exports.get(module).is_some_and(|keys| keys.contains(key))
        })
    }

    fn cell_name_in_replacement(&self, module: &str, key: &NameKey) -> bool {
        self.draft().as_ref().is_some_and(|draft| {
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
        if (key.single_publication() || binding_member(key))
            && self
                .saved_name_context()
                .is_some_and(|(module, _)| owner(&candidate) != module)
        {
            return Ok(None);
        }
        Err(crate::error::SemanticError::new(
            crate::error::SemanticErrorKind::DuplicateDeclaration,
            format!("duplicate export {}", key.diagnostic()),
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
        crate::semantic_plan::domains::Domain::dimension_cell(cell, &mut self.fetch())
    }

    pub(crate) fn cell_base_key(&self, root: &NominalDeclKey) -> Result<Option<CellId>> {
        let Some(name) = self.cell_get_name(&NameKey::base_key(root)?)? else {
            return Ok(None);
        };
        let field = self.require_cell(&name.cell)?;
        let Operation::SourceField {
            key, unique: true, ..
        } = &field.formula.operation
        else {
            return Err(crate::CoreError::Internal(
                "invalid local key declaration".into(),
            ));
        };
        // A failed declaration still owns its diagnostic. A parked public
        // metric cannot contribute an identity until its exact key is free.
        if !matches!(field.result.r#type, StaticType::Metric(_))
            || !self
                .cell_get_name(&self.cell_current_domain_key(&key.name_key(), &name.cell)?)?
                .is_some_and(|metric| metric.cell == name.cell && owner(&metric) == owner(&name))
        {
            return Ok(None);
        }
        Ok(Some(name.cell))
    }

    pub(crate) fn has_display_values(&self) -> bool {
        !self.raw_names(NameKey::DISPLAY_PREFIX, None, None).is_empty()
    }

    pub(crate) fn cell_display_value(
        &self,
        domain: &crate::semantic_plan::domains::Domain,
    ) -> Result<Option<Name>> {
        let mut selected = None;
        for (_, value) in self.raw_names(
            NameKey::DISPLAY_PREFIX,
            domain.declared_root().map(std::slice::from_ref),
            None,
        ) {
            if !matches!(
                self.require_result(&value.cell)?.r#type,
                StaticType::Metric(_)
            ) {
                continue;
            }
            let expected = self
                .formula(&value.cell)?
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
                None => match dtype.logical_node() {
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
        if self.draft().is_some() {
            return Err("name publication already active".into());
        }
        *self.writer()?.name_draft.borrow_mut() = Some(Draft {
            depth: 1,
            wave: true,
            ..Default::default()
        });
        *self.writer()?.saved_name_owner.borrow_mut() = Some((module.into(), true));
        self.writer()?.module_files.borrow_mut().clear();
        Ok(())
    }

    pub(crate) fn saved_name_scope(
        &self,
        module: &str,
        factory: bool,
        replace: bool,
    ) -> Result<()> {
        let replace_errors = {
            let mut current = self.writer()?.name_draft.borrow_mut();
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
            if let Some(draft) = self.writer()?.name_draft.borrow_mut().as_mut() {
                draft.exports.entry(module.into()).or_default();
            }
            for key in keys {
                if self.cell_get_name(&key)?.is_some_and(|value| {
                    owner(&value) == module && value.metadata.is_factory() == factory
                }) {
                    if let Some(draft) = self.writer()?.name_draft.borrow_mut().as_mut() {
                        draft
                            .exports
                            .get_mut(module)
                            .expect("current module")
                            .remove(&key);
                        // Memo roots stay live until this wave knows which calls were used.
                        if !key.call_output() {
                            // Selectors already hide a retiring declaration.
                            self.names_changed(&key);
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
                self.clear_module_diagnostics(module)?;
            }
        }
        *self.writer()?.saved_name_owner.borrow_mut() = Some((module.into(), factory));
        Ok(())
    }

    pub(crate) fn saved_name_scope_finish(
        &self,
        module: &str,
        factory: bool,
    ) -> Result<Vec<NameKey>> {
        let keys = self
            .writer()?
            .name_draft
            .borrow_mut()
            .as_mut()
            .and_then(|draft| draft.retiring.remove(&(module.into(), factory)))
            .unwrap_or_default();
        for key in &keys {
            self.remove_owned_name(key, module, Some(factory))?;
        }
        let mut changed = keys;
        if let Some(draft) = self.draft().as_ref() {
            changed.extend(draft.exports.get(module).into_iter().flatten().cloned());
        }
        Ok(changed.into_iter().collect())
    }

    fn remove_owned_name(&self, key: &NameKey, module: &str, phase: Option<bool>) -> Result<()> {
        if self.cell_stored_name(key)?.is_some_and(|value| {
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

    /// Retire the private names of a failed execution before its root
    /// diagnostic is published. A failed factory retires its own declarations.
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

    fn cell_module_export_keys(&self, module: &str) -> Result<BTreeSet<NameKey>> {
        let mut keys = self
            .module_export_names(module)?
            .into_iter()
            .collect::<BTreeSet<_>>();
        if let Some(draft) = self.draft().as_ref() {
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
        let mut current = self.writer()?.name_draft.borrow_mut();
        let Some(draft) = current.as_mut() else {
            return Ok(());
        };
        for key in &draft.changes {
            self.store_draft_name(draft, key)?;
        }
        // A module may expose its new bindings before the saved cell wave
        // runs. Retain the subscriptions without writing these rows again.
        draft
            .selection_changes
            .extend(std::mem::take(&mut draft.changes));
        Ok(())
    }

    pub(super) fn cell_sync_wave_roots(&self, keys: &BTreeSet<NameKey>) -> Result<()> {
        let current = self.draft();
        let Some(draft) = current.as_ref() else {
            return Ok(());
        };
        for key in keys {
            if draft.names.get(key).is_some() {
                self.store_draft_name(draft, key)?;
            }
        }
        Ok(())
    }

    pub(crate) fn take_cell_name_changes(&self) -> Result<BTreeSet<NameKey>> {
        let mut current = self.writer()?.name_draft.borrow_mut();
        let Some(draft) = current.as_mut() else {
            return Ok(BTreeSet::new());
        };
        // An intermediate binding may already have users even if it was
        // changed back within this wave.
        let mut changed = std::mem::take(&mut draft.changes);
        changed.append(&mut draft.selection_changes);
        let subscriptions = changed
            .iter()
            .flat_map(NameKey::subscriptions)
            .collect::<Vec<_>>();
        changed.extend(subscriptions);
        Ok(changed)
    }

    pub(crate) fn saved_names_end(&self) {
        if let Some(wave) = self.rebuilding() {
            wave.saved_name_owner.take();
        }
    }

    #[cfg(test)]
    pub(crate) fn cell_names_begin(&self) {
        let mut current = self.writer().unwrap().name_draft.borrow_mut();
        current.get_or_insert_with(Draft::default).depth += 1;
    }

    pub(crate) fn cell_names_outermost(&self) -> bool {
        self.draft().as_ref().is_some_and(|draft| draft.depth == 1)
    }

    pub(crate) fn cell_names_prepare(&self) -> Result<()> {
        let (unfinished, missing_factories, retiring_calls) = {
            let current = self.draft();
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
            let mut current = self.writer()?.name_draft.borrow_mut();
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
        if let Some(draft) = self.writer()?.name_draft.borrow_mut().as_mut() {
            self.stage_name(draft, address.clone(), Some(name.clone()))?;
        }
        self.stage_contract(&address, key, binding)
    }

    /// Neither a failed implementation nor a failed requirement retains the
    /// previous contract. Only implementations belong to population ranges.
    fn forwarded_target(&self, name: &Name) -> Option<CellId> {
        if !matches!(
            name.metadata.provenance,
            NameProvenance::PhysicalBinding {
                kind: BindingKind::Recovery | BindingKind::Requirement,
                ..
            }
        ) {
            return None;
        }
        let binding = self.cell(&name.cell)?;
        match (
            &binding.formula.operation,
            binding.formula.inputs.as_slice(),
        ) {
            (Operation::Error(_), [Input::Cell(target), Input::Cell(_)]) => Some(*target),
            _ => None,
        }
    }

    /// Index the role saved in the name, even on reopen before the physical
    /// contracts are loaded. The planner and its manifest use this same range.
    fn recovery_selector(&self, key: &NameKey, name: &Name) -> Result<Option<RecoverySelector>> {
        use crate::semantic_plan::values::{population_key, population_of};

        if !matches!(key, NameKey::Project(ProjectName::Binding(_)))
            || !matches!(
                name.metadata.provenance,
                NameProvenance::PhysicalBinding {
                    kind: BindingKind::Recovery,
                    ..
                }
            )
        {
            return Ok(None);
        }
        let forwarded = self.forwarded_target(name);
        let target = self.require_cell(forwarded.as_ref().unwrap_or(&name.cell))?;
        population_of(target.result.value.clone())
            .map(|source| {
                Ok((
                    population_key(&source, &target.formula, self.fetch())?,
                    forwarded.is_some(),
                ))
            })
            .transpose()
    }

    /// Ordered published groups for one population. Even a negative read is
    /// part of the plan manifest. Failed bindings have their own diagnostic
    /// range and do not invalidate otherwise usable groups.
    pub(crate) fn recovery_candidates(
        &self,
        population: &str,
        failed: bool,
    ) -> Result<Vec<(String, super::super::bindings::Recovery)>> {
        self.observe_read(|reads| reads.population(population));
        let mut eligible = Vec::new();
        let selector = (population.into(), failed);
        let candidates = {
            let revision = self.revision_index.borrow();
            let current = self.draft();
            let draft = current.as_ref().map(|draft| &draft.names);
            revision
                .names
                .recoveries(&selector)
                .filter(|key| draft.is_none_or(|draft| draft.get(key).is_none()))
                .chain(
                    draft
                        .into_iter()
                        .flat_map(|draft| draft.recoveries(&selector)),
                )
                .cloned()
                .collect::<BTreeSet<_>>()
        };
        for key in candidates {
            let NameKey::Project(ProjectName::Binding(binding)) = key else {
                unreachable!("recovery selector indexes only binding names");
            };
            let Some(contract) = self.checked_physical_binding(&binding)? else {
                continue;
            };
            let Contract::Recovery(recovery) = contract.contract else {
                return Err("population binding has no recovery contract".into());
            };
            crate::interrupt::planning_charge(1)?;
            eligible.push((binding, recovery));
        }
        Ok(eligible)
    }

    /// Save `binding` under `key` with the Name at `address`.
    fn stage_contract(&self, address: &NameKey, key: &str, binding: PhysicalBinding) -> Result<()> {
        if let Some(draft) = self.writer()?.name_draft.borrow_mut().as_mut() {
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
            .draft()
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
        let current = self.draft();
        let draft = current.as_ref()?;
        let address = NameKey::Project(ProjectName::Binding(key.into()));
        match draft.names.get(&address)? {
            Some(name) if self.forwarded_target(name).is_some() => Some(None),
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
            .map(|(key, cell)| match self.require_result(&cell)?.value {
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
        if self.formula(&value.cell)?.is_none() {
            return Err("name without a formula cell".into());
        }
        let factory = value.metadata.is_factory();
        let replace = self
            .writer()?
            .name_draft
            .borrow_mut()
            .as_mut()
            .and_then(|draft| draft.retiring.get_mut(&(owner(&value).into(), factory)))
            .is_some_and(|keys| keys.remove(key));
        if replace {
            self.remove_owned_name(key, owner(&value), Some(factory))?;
        }
        let previous = self.cell_stored_name(key)?;
        if let Some(previous) =
            previous.filter(|previous| !self.cell_declaration_retiring(owner(previous), key))
        {
            if key.single_publication() {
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
            if let Some(draft) = self.writer()?.name_draft.borrow_mut().as_mut() {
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
                    self.formula(&candidate.cell)?,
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
            // Each memo records the namespace it declares, even when its
            // caller already did. Keep the module's first declaration site.
            if matches!(key, NameKey::Project(ProjectName::Namespace(_)))
                && (owner(&previous) == owner(value)
                    || self
                        .cell_get_name(&Self::parked_key(key, owner(value)))?
                        .is_some())
            {
                self.capture_name(key, value);
                return Ok(());
            }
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

    /// There is one registry per family, even when separate modules publish
    /// different histories in the same metric namespace. Keep each module's
    /// claim on the same field so that withdrawing one restores the other.
    pub(crate) fn put_batch_role(&self, key: &NameKey, value: &Name) -> Result<()> {
        if let Some(previous) = self.cell_get_name(key)?.filter(|n| n.cell == value.cell) {
            if owner(&previous) == owner(value) {
                self.capture_name(key, value);
                return Ok(());
            }
            if owner(&previous) < owner(value) {
                return self.cell_park(key, value, None, false);
            }
            self.cell_park(key, &previous, None, false)?;
            self.cell_delete_name(key)?;
        }
        self.cell_put_name(key, value)
    }

    pub(in crate::storage) fn withdraw_batch_role(
        &self,
        key: &NameKey,
        module: &str,
        cell: &CellId,
    ) -> Result<()> {
        self.cell_remove_candidate(key, module, cell)?;
        let parked = Self::parked_key(key, module);
        self.cell_remove_candidate(&parked, module, cell)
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
        if let Some(draft) = self.writer()?.name_draft.borrow_mut().as_mut() {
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
        let message = format!("duplicate export {}", key.diagnostic());
        let cell = self.save_cell(
            Formula {
                operation: operation::Operation::Error(message.clone()),
                inputs: vec![],
            },
            crate::semantic_plan::values::Completed::new(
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
            if let Some(draft) = self.writer()?.name_draft.borrow_mut().as_mut() {
                self.stage_name(draft, (**key).clone(), Some(value.clone()))?;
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
        if crate::canonical::key(&self.cell_stored_name(key)?)? == crate::canonical::key(&value)? {
            return Ok(());
        }
        if !key.builtin() {
            if let Some(draft) = self.writer()?.name_draft.borrow_mut().as_mut() {
                draft.changes.insert(key.clone());
                if value.is_none() {
                    if let NameKey::Project(ProjectName::Binding(binding)) = key {
                        draft.bindings.remove(binding);
                    }
                    if let Some(binding) = parked_contract(key) {
                        draft.bindings.remove(&binding);
                    }
                }
                return self.stage_name(draft, key.clone(), value);
            }
        }
        self.store_name(key, value.as_ref())
    }

    pub(in crate::storage) fn cell_current_domain_key(
        &self,
        key: &NameKey,
        cell: &CellId,
    ) -> Result<NameKey> {
        // A parked publication is addressed by the key its domain gives now.
        if let NameKey::Project(ProjectName::Parked { key: exact, .. }) = key {
            return self.cell_current_domain_key(exact, cell);
        }
        if let NameKey::Project(ProjectName::ArrivalCandidate { publication, .. }) = key {
            let root = crate::storage::bindings::fact::owner_key(*cell, &mut self.fetch())?;
            return Ok(NameKey::Project(ProjectName::ArrivalCandidate {
                root,
                publication: publication.clone(),
            }));
        }
        // A saved local descriptor is addressed by its source site and cell.
        // It follows a replacement just as a publication follows its domain;
        // retaining the old cell in the address differs from a cold build.
        if let NameKey::Project(ProjectName::MemberRead {
            module, path, field, member_path, ..
        }) = key
        {
            return Ok(NameKey::Project(ProjectName::MemberRead {
                module: module.clone(),
                path: path.clone(),
                field: *field,
                cell: *cell,
                member_path: member_path.clone(),
            }));
        }
        if let NameKey::LocalValidation { module, site, .. } = key {
            return Ok(NameKey::LocalValidation {
                module: module.clone(),
                site: site.clone(),
                check: *cell,
            });
        }
        if let NameKey::Project(ProjectName::LocalDimension { path, reference }) = key {
            let (site, _) = reference.rsplit_once(':').ok_or_else(|| {
                crate::CoreError::Internal("local dimension name without its saved site".into())
            })?;
            return Ok(NameKey::Project(ProjectName::LocalDimension {
                path: path.clone(),
                reference: format!("{site}:{cell}"),
            }));
        }
        if !matches!(
            key,
            NameKey::Metric {
                namespace: NameNamespace::Public(_),
                ..
            } | NameKey::Project(ProjectName::DisplayValue(_) | ProjectName::BaseKey(_))
        ) {
            return Ok(key.clone());
        }
        let domain = crate::semantic_plan::domains::Domain::metric_cell(cell, &mut self.fetch())?;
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
            (NameKey::Project(ProjectName::BaseKey(_)), Some(domain)) => {
                Ok(NameKey::Project(ProjectName::BaseKey(domain.key()?)))
            }
            (NameKey::Metric { .. }, None)
            | (NameKey::Project(ProjectName::DisplayValue(_) | ProjectName::BaseKey(_)), None) => {
                let formula = self.formula(cell)?.ok_or("missing publication formula")?;
                let Some(CellInput::Cell(domain)) = formula.inputs.first() else {
                    return Ok(key.clone());
                };
                match key {
                    NameKey::Metric {
                        namespace, name, ..
                    } => Ok(NameKey::metric(namespace.clone(), name, *domain)),
                    NameKey::Project(ProjectName::BaseKey(_)) => {
                        Ok(NameKey::Project(ProjectName::BaseKey(*domain)))
                    }
                    _ => Ok(NameKey::Project(ProjectName::DisplayValue(*domain))),
                }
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
            .cell_stored_name(key)?
            .filter(|value| &value.cell == old && owner(value) == module)
            .filter(|_| !self.cell_name_in_replacement(module, key))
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
                Some(holder)
                    if owner(&holder) == owner(&candidate)
                        && !matches!(
                            &target,
                            NameKey::Project(
                                ProjectName::LocalDimension { .. } | ProjectName::MemberRead { .. }
                            )
                            | NameKey::LocalValidation { .. }
                        ) =>
                {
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
        if crate::canonical::key(&previous)? == crate::canonical::key(&value)? {
            return Ok(());
        }
        let recovery = value
            .map(|name| self.recovery_selector(key, name))
            .transpose()?
            .flatten();
        let old = previous.as_ref();
        if let NameKey::Project(ProjectName::Binding(name)) = key {
            if value.is_none_or(|name| self.forwarded_target(name).is_some()) {
                self.physical_remove(name)?;
            }
        }
        if let (None, Some(name)) = (value, parked_contract(key)) {
            self.physical_remove(&name)?;
        }
        if let NameKey::Project(ProjectName::MemberRead {
            module, path, field, ..
        }) = key
        {
            self.store_member_region(key, module, path, *field, value.is_some())?;
        }
        if let NameKey::Project(ProjectName::LocalDimension { .. }) = key {
            // The outgoing token belongs to the previous source, before
            // position mapping can mark an old anchor unresolved.
            self.update_prepared_region(key, self.saved_name(key).as_ref(), value)?;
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
                if adding && self.formula(&current.cell)?.is_none() {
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
        })?;
        let mut revision = self.revision_index.borrow_mut();
        if let Some(stored) = stored {
            let root = self.name_root(key, &stored);
            let visible = self.visible_namespace_member(key, &stored);
            revision
                .names
                .set(key.clone(), Some(stored), root, visible, recovery);
        } else {
            revision.names.remove(key);
        }
        if key.builtin() {
            revision.sdk_types = self.index_sdk_types(&revision.names);
        }
        self.names_changed(key);
        Ok(())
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
        use crate::semantic_plan::evaluation::SelectionCondition;
        let mut cycle_metrics = BTreeSet::new();
        let mut conflict = None;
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
                .formula(&input)?
                .ok_or("diagnostic without original formula")?;
            if let Some(condition) = formula.operation.condition() {
                if condition.message() == cause.as_str() {
                    cycle_metrics.extend(condition.metrics());
                    if conflict.is_none()
                        && matches!(condition, SelectionCondition::RejectedNameConflict { .. })
                    {
                        // The publication can inherit the error from a read.
                        // Its related declarations belong to that read's scope.
                        conflict = Some(formula.clone());
                    }
                }
            }
            if cause.kind == crate::error::SemanticErrorKind::InvalidBaseDimension
                && matches!(
                    formula.operation,
                    operation::Operation::Dimension { .. }
                        | operation::Operation::CheckDimensionParent
                        | operation::Operation::SourceField { .. }
                )
            {
                if let Some(Input::Cell(domain)) = formula.inputs.first() {
                    if let Some(Formula {
                        operation: operation::Operation::NamedValue { key, .. },
                        ..
                    }) = self.formula(domain)?
                    {
                        if let Some(creation) = self.cell_dimension_construction(&key)? {
                            diagnostic.related = vec![creation.into()];
                        }
                    }
                }
            }
            for input in formula.inputs {
                if let Input::Cell(input) = input {
                    if matches!(self.require_result(&input)?.value,crate::semantic_plan::values::Value::Error(ref input_cause) if input_cause==&cause)
                    {
                        pending.push(input);
                    }
                }
            }
        }
        let mut conflicts = Vec::new();
        let formula = self.formula(cell)?.ok_or("error without a formula")?;
        if let Some(lookup) = &conflict {
            if let Some(SelectionCondition::RejectedNameConflict { conflicts: groups }) =
                lookup.operation.condition()
            {
                let mut bindings = Vec::new();
                for key in groups.iter().flat_map(|group| &group.bindings) {
                    if let Some(binding) = self.cell_get_name(key)? {
                        bindings.push((key, binding));
                    }
                }
                let labels = self.metric_diagnostic_labels(
                    bindings.iter().map(|(key, binding)| (*key, &binding.cell)),
                )?;
                for ((_, binding), label) in bindings.into_iter().zip(labels) {
                    conflicts.extend(binding.metadata.related(Some(label)));
                }
            }
        }
        if !cycle_metrics.is_empty() {
            let mut places = Vec::new();
            let mut metric_shapes = BTreeMap::new();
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
                        Some(domain) => crate::semantic_plan::domains::Domain::metric_cell(
                            &candidate.cell,
                            &mut self.fetch(),
                        )?
                        .map(|_| domain.to_string()),
                        None => crate::semantic_plan::evaluation::Evaluator::recover_metric_shape(
                            &candidate.cell,
                            &mut self.fetch(),
                            &mut metric_shapes,
                        )?
                        .map(|shape| shape.domain.hash())
                        .transpose()?,
                    };
                    let rejected = self
                        .formula(&candidate.cell)?
                        .and_then(|formula| formula.operation.condition().cloned())
                        .is_some_and(|condition| condition.metrics().contains(key));
                    if !rejected && domain != key.domain {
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
            let scope = conflict.as_ref().unwrap_or(&formula);
            for input in &scope.inputs {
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
            Sha256::digest(crate::canonical::key(&diagnostic)?)
        );
        let address = NameKey::Diagnostic {
            module: metadata.owner().to_owned(),
            name: key.clone(),
        };
        if !matches!(subject, DiagnosticSubject::Name(_))
            && self.cell_get_name(&address)?.is_some_and(|existing| {
                matches!(
                    existing.metadata.diagnostic_subject(),
                    Some(DiagnosticSubject::Name(_))
                )
            })
        {
            return Ok(Some(address));
        }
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

    pub(crate) fn metric_diagnostic_labels<'a>(
        &self,
        bindings: impl IntoIterator<Item = (&'a NameKey, &'a CellId)>,
    ) -> Result<Vec<String>> {
        let bindings = bindings.into_iter().collect::<Vec<_>>();
        let mut counts = std::collections::BTreeMap::new();
        for (key, _) in &bindings {
            *counts.entry(key.member()).or_insert(0usize) += 1;
        }
        bindings
            .iter()
            .map(|(key, cell)| self.metric_diagnostic_label(key, cell, counts[&key.member()] > 1))
            .collect()
    }

    fn metric_diagnostic_label(
        &self,
        key: &NameKey,
        cell: &CellId,
        needs_domain: bool,
    ) -> Result<String> {
        if !needs_domain {
            return Ok(key.to_string());
        }
        if let (Some((namespace, name)), StaticType::Metric(metric)) =
            (key.member(), self.require_result(cell)?.r#type)
        {
            // This also runs while the module graph is executing a declaration.
            // Diagnostic labels use the declared domain's spelling; reading
            // the active file scope here would reenter the mutable builder.
            let domain = crate::type_presentation::qualified(&metric.domain)?;
            let prefix = format!("{namespace}.");
            let domain = domain.strip_prefix(&prefix).unwrap_or(&domain);
            return Ok(format!("{namespace}.{domain}.{name}"));
        }
        Ok(key.to_string())
    }

    pub(crate) fn cell_error_message(&self, binding: &Name) -> Result<String> {
        match self.require_result(&binding.cell)?.value {
            crate::semantic_plan::values::Value::Error(cause) => {
                let message = cause.into_message();
                if let (
                    Some(DiagnosticSubject::Name(NameKey::Project(ProjectName::DefaultNamespace(path)))),
                    Some(first),
                ) = (
                    binding.metadata.diagnostic_subject(),
                    binding.metadata.diagnostic().and_then(|site| site.related.first()),
                ) {
                    return Ok(format!(
                        "the default namespace of {path} is already set at line {}; {message}",
                        first.location.line
                    ));
                }
                Ok(message)
            }
            _ => Err("error name without an error result".into()),
        }
    }

    pub(crate) fn cell_errors(&self, path: Option<&str>) -> Result<Vec<CellDiagnostic>> {
        let names = self.cell_diagnostic_names(None)?;
        self.cell_errors_from(path, &names)
    }

    pub(crate) fn cell_errors_from(
        &self,
        path: Option<&str>,
        names: &[(NameKey, Name)],
    ) -> Result<Vec<CellDiagnostic>> {
        let waits = names.iter().filter_map(|(_, binding)| {
            let DiagnosticSubject::ExportWait { namespace, name } =
                binding.metadata.diagnostic_subject()?
            else {
                return None;
            };
            Some((
                owner(binding),
                RelatedLocation {
                    location: binding.metadata.diagnostic()?.location.clone(),
                    name: Some(format!("{} is waiting for {namespace}.{name}", owner(binding))),
                },
            ))
        }).collect::<Vec<_>>();
        // Invalidating an aborted module can produce new errors while the
        // graph withdraws its publications. Only report the abort itself
        // for that module. Syntax recovery can keep independent declarations.
        let failed_modules = names
            .iter()
            .filter_map(|(_, binding)| {
                binding.metadata.diagnostic().and_then(|site| {
                    (site.code == Some(DiagnosticCode::ModuleFailure)).then(|| owner(binding))
                })
            })
            .collect::<BTreeSet<_>>();
        let belongs_to_aborted_attempt = |binding: &Name, site: &DiagnosticSite| {
            site.code != Some(DiagnosticCode::ModuleFailure)
                && failed_modules.contains(owner(binding))
        };
        // A file reports one cause once, at the diagnosed operation where it
        // originates. Dependent expression sites carry the same Error value.
        // A published name keeps its own diagnostic for an error of its own
        // formula; a name on a domain failed in the same file does not.
        let mut reported = BTreeMap::<&str, BTreeSet<_>>::new();
        // A failed module reports its own cause; readers of its publications
        // in any file inherit it. Keep those origins once across all files.
        let mut failures = BTreeSet::new();
        for (_, binding) in names {
            if let Some(site) = binding.metadata.diagnostic() {
                if belongs_to_aborted_attempt(binding, site) {
                    continue;
                }
                if site.code == Some(DiagnosticCode::ModuleFailure) {
                    failures.insert(binding.cell);
                } else if path.is_none_or(|path| site.location.path == path) {
                    reported
                        .entry(site.location.path.as_str())
                        .or_default()
                        .insert(binding.cell);
                }
            }
        }
        #[cfg(test)]
        crate::interrupt::count_work_units(
            crate::interrupt::WorkKind::DiagnosticOrigins,
            (failures.len() + reported.values().map(BTreeSet::len).sum::<usize>()) as u64,
        );
        let mut shown = Vec::new();
        // Unnamed lookups shown in each file.
        let mut shown_lookups = BTreeMap::<_, BTreeSet<_>>::new();
        for (_, binding) in names {
            let Some(site) = binding.metadata.diagnostic() else {
                continue;
            };
            if belongs_to_aborted_attempt(binding, site)
                || path.is_some_and(|path| site.location.path != path)
            {
                continue;
            }
            // A table built over a failed column repeats that column's cause.
            let table = matches!(
                self.formula(&binding.cell)?
                    .map(|formula| formula.operation),
                Some(operation::Operation::ImplementationRepresentation { .. }
                    | operation::Operation::ImplementationWriter(_))
            );
            let named = !table
                && matches!(
                    binding.metadata.diagnostic_subject(),
                    Some(DiagnosticSubject::Name(key)) if !matches!(key, NameKey::LocalValidation { .. })
                );
            let local = reported.get(site.location.path.as_str());
            if (!named || self.cell_domain_failed(&binding.cell)?)
                && self.cell_inherits_error_matching(&binding.cell, |input| {
                    failures.contains(input) || local.is_some_and(|cells| cells.contains(input))
                })?
            {
                continue;
            }
            if !named {
                shown_lookups
                    .entry(site.location.path.clone())
                    .or_default()
                    .insert(binding.cell);
            }
            shown.push((named, site.clone(), binding));
        }
        let mut diagnostics = BTreeSet::new();
        let mut showed_waits = false;
        for (named, mut site, binding) in shown {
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
            // Present the shared list once per query. As waits change, an
            // unchanged module's saved diagnostic keeps its own call site.
            if !showed_waits && matches!(binding.metadata.diagnostic_subject(),
                Some(DiagnosticSubject::ExportWait { .. }))
            {
                site.related.extend(waits.iter().filter_map(|(module, place)| {
                    (*module != owner(binding)).then(|| place.clone())
                }));
                showed_waits = true;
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
        let Value::Error(cause) = self.require_result(cell)?.value else {
            return Ok(false);
        };
        let Some(formula) = self.formula(cell)? else {
            return Ok(false);
        };
        let failed = |input: &CellId| -> Result<bool> {
            Ok(self.result(input)?.is_some_and(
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
    pub(crate) fn cell_inherits_reported_error(
        &self,
        cell: &CellId,
        reported: &BTreeSet<CellId>,
    ) -> Result<bool> {
        self.cell_inherits_error_matching(cell, |input| reported.contains(input))
    }

    fn cell_inherits_error_matching(
        &self,
        cell: &CellId,
        reported: impl Fn(&CellId) -> bool,
    ) -> Result<bool> {
        use crate::semantic_plan::values::Value;
        let Value::Error(cause) = self.require_result(cell)?.value else {
            return Ok(false);
        };
        let mut pending = vec![*cell];
        let mut seen = BTreeSet::new();
        while let Some(input) = pending.pop() {
            if !seen.insert(input) {
                continue;
            }
            if input != *cell && reported(&input) {
                return Ok(true);
            }
            let Some(formula) = self.formula(&input)? else {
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
                    match self.result(&id)?.map(|result| result.value) {
                        Some(Value::Error(ref prev)) if prev == &cause => pending.push(id),
                        // A selected view lists its member cells in its value.
                        Some(Value::Composition { members, .. }) => {
                            for (_, member) in members {
                                if self.result(&member)?.is_some_and(|result| {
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

    /// Read an exact key or its typed range from the current name revision.
    pub(crate) fn cell_selector_bindings(
        &self,
        key: &NameKey,
    ) -> Result<Vec<crate::semantic_plan::evaluation::NameBinding>> {
        let rows = match key {
            NameKey::MetricFamily { namespace, name } => {
                self.raw_names(&NameKey::metric_prefix(namespace, name), None, None)
            }
            NameKey::NamespaceMembers { namespace } => {
                self.raw_names(&NameKey::namespace_prefix(namespace), None, None)
            }
            NameKey::NamespaceIncludes { namespace } => {
                self.raw_names(&NameKey::include_prefix(namespace), None, None)
            }
            NameKey::Project(writer @ (ProjectName::Writer(_) | ProjectName::ArrivalOwner(_))) => {
                // Like an ordinary duplicate export, keep one deterministic
                // holder and reject the other publications at their own sites.
                // Failed equations and keys reserve no physical address.
                let prefix = match writer {
                    ProjectName::Writer(address) => NameKey::writer_prefix(address),
                    ProjectName::ArrivalOwner(root) => NameKey::arrival_prefix(root),
                    _ => unreachable!(),
                };
                for (key, name) in self.raw_names(&prefix, None, None) {
                    if self.cell_error(&name.cell)?.is_none() {
                        return Ok(vec![Self::selection_binding(key, name)]);
                    }
                }
                return Ok(Vec::new());
            }
            _ => return Ok(self.current_selector_binding(key).into_iter().collect()),
        };
        Ok(rows
            .into_iter()
            .map(|(key, name)| Self::selection_binding(key, name))
            .collect())
    }

    pub(crate) fn nominal_selection_bindings(
        &self,
        key: &NameKey,
        roots: &[NominalDeclKey],
    ) -> Result<(Vec<crate::semantic_plan::evaluation::NameBinding>, bool)> {
        let rows = match key {
            NameKey::NamespaceMembers { namespace } => {
                self.raw_names(&[], Some(roots), Some(namespace))
            }
            NameKey::NamespaceIncludes { namespace } => {
                self.raw_names(&NameKey::include_prefix(namespace), None, None)
            }
            NameKey::MetricFamily { namespace, name } => {
                let prefix = NameKey::metric_prefix(namespace, name);
                let rows = self.raw_names(&prefix, Some(roots), None);
                let other = rows.is_empty()
                    && (self
                        .revision_index
                        .borrow()
                        .names
                        .has_other_roots(&prefix, roots)
                        || self
                            .draft()
                            .as_ref()
                            .is_some_and(|draft| draft.names.has_other_roots(&prefix, roots)))
                    && !self.raw_names(&prefix, None, None).is_empty();
                return Ok((
                    rows.into_iter()
                        .map(|(key, name)| Self::selection_binding(key, name))
                        .collect(),
                    other,
                ));
            }
            _ => {
                return Err(crate::CoreError::Internal(
                    "nominal lookup requires a name range".into(),
                ))
            }
        };
        Ok((
            rows.into_iter()
                .map(|(key, name)| Self::selection_binding(key, name))
                .collect(),
            false,
        ))
    }

    /// Independent terminal roots have no compatibility pairs. Subscribe the
    /// validation cell to the whole family, but connect only candidates whose
    /// domains can influence the verdict.
    pub(crate) fn metric_validation_bindings(
        &self,
        key: &NameKey,
    ) -> Result<Vec<crate::semantic_plan::evaluation::NameBinding>> {
        let NameKey::MetricFamily { namespace, name } = key else {
            return Err(crate::CoreError::Internal(
                "metric validation requires a family".into(),
            ));
        };
        let prefix = NameKey::metric_prefix(namespace, name);
        let base = self.revision_index.borrow();
        let draft = self.draft();
        let visible = [
            base.names.buckets(&prefix),
            draft
                .as_ref()
                .and_then(|draft| draft.names.buckets(&prefix)),
        ];
        if visible
            .iter()
            .flatten()
            .any(|buckets| buckets.contains_key(&None))
        {
            return Ok(self
                .raw_names(&prefix, None, None)
                .into_iter()
                .map(|(key, name)| Self::selection_binding(key, name))
                .collect());
        }
        // Preserve the single-candidate recipe. A row already synced into
        // the writer is still one declaration when it also exists in draft.
        let mut first = Vec::new();
        'find_two: for buckets in visible.into_iter().flatten() {
            for key in buckets.values().flat_map(|keys| keys.iter()) {
                if first.first().is_some_and(
                    |found: &crate::semantic_plan::evaluation::NameBinding| &found.key == key,
                ) {
                    continue;
                }
                if let Some(binding) = self.current_selector_binding(key) {
                    first.push(binding);
                    if first.len() == 2 {
                        break 'find_two;
                    }
                }
            }
        }
        if first.len() < 2 {
            return Ok(first);
        }

        let mut repeated = BTreeMap::<_, BTreeSet<_>>::new();
        for (left, right) in [(visible[0], visible[1]), (visible[1], visible[0])] {
            if let Some(left) = left {
                for (root, names) in left {
                    let other = right.and_then(|other| other.get(root));
                    let single = names.len() == 1 && other.is_none_or(|other| other == names);
                    if !single {
                        repeated.entry(root).or_default().extend(names.iter());
                    }
                }
            }
        }
        let mut selected = Vec::new();
        for (root, keys) in repeated {
            let start = selected.len();
            selected.extend(keys.into_iter().filter_map(|key| {
                let binding = self.current_selector_binding(key)?;
                (self.metric_root(&binding.cell).as_ref() == root.as_ref()).then_some(binding)
            }));
            if selected.len() == start + 1 {
                selected.truncate(start);
            }
        }
        Ok(selected)
    }

    fn current_selector_binding(
        &self,
        key: &NameKey,
    ) -> Option<crate::semantic_plan::evaluation::NameBinding> {
        let draft = self.draft();
        let name = draft
            .as_ref()
            .and_then(|draft| draft.names.get(key))
            .cloned()
            .unwrap_or_else(|| self.saved_name(key));
        drop(draft);
        name.filter(|name| !self.cell_declaration_retiring(owner(name), key))
            .map(|name| Self::selection_binding(key.clone(), name))
    }

    fn selection_binding(
        key: NameKey,
        name: Name,
    ) -> crate::semantic_plan::evaluation::NameBinding {
        crate::semantic_plan::evaluation::NameBinding {
            key,
            cell: name.cell,
            source: name.source,
        }
    }

    pub(crate) fn cell_metric_family(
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

    pub(crate) fn take_catalog_changes(
        &self,
    ) -> BTreeMap<Option<NominalDeclKey>, BTreeSet<String>> {
        let Some(wave) = self.rebuilding() else {
            return BTreeMap::new();
        };
        wave.name_draft
            .borrow_mut()
            .as_mut()
            .map(|draft| std::mem::take(&mut draft.catalog_changes))
            .unwrap_or_default()
    }

    pub(crate) fn catalog_bindings(&self, roots: &[NominalDeclKey]) -> Vec<(NameKey, Name)> {
        self.observe_read(|reads| reads.catalog(NameKey::BINDING_PREFIX, roots));
        self.raw_names(NameKey::BINDING_PREFIX, Some(roots), None)
            .into_iter()
            .filter(|(_, entry)| table_publication(entry))
            .collect()
    }

    pub(crate) fn catalog_requests(&self, roots: &[NominalDeclKey]) -> Vec<(NameKey, Name)> {
        self.observe_read(|reads| reads.catalog(&[7], roots));
        self.raw_names(&[7], Some(roots), None)
    }

    fn raw_names(
        &self,
        prefix: &[u8],
        root: Option<&[NominalDeclKey]>,
        namespace: Option<&NameNamespace>,
    ) -> Vec<(NameKey, Name)> {
        fn gather<'a>(
            rows: &'a NameIndex,
            prefix: &'a [u8],
            root: Option<&[NominalDeclKey]>,
            namespace: Option<&NameNamespace>,
        ) -> Box<dyn Iterator<Item = (&'a NameKey, &'a Option<Name>)> + 'a> {
            match (root, namespace) {
                (Some(root), Some(namespace)) => Box::new(rows.members(namespace, root)),
                (Some(root), None) => Box::new(rows.rooted(prefix, root)),
                (None, _) => Box::new(rows.with_prefix(prefix)),
            }
        }
        let draft = self.draft();
        let draft = draft.as_ref();
        let revision = self.revision_index.borrow();
        gather(&revision.names, prefix, root, namespace)
            .filter(|(key, _)| draft.is_none_or(|draft| draft.names.get(key).is_none()))
            .chain(
                draft
                    .into_iter()
                    .flat_map(|draft| gather(&draft.names, prefix, root, namespace)),
            )
            .filter_map(|(key, name)| {
                let name = name.as_ref()?;
                let retiring = draft.is_some_and(|draft| {
                    draft
                        .retiring
                        .iter()
                        .any(|((module, _), keys)| module == owner(name) && keys.contains(key))
                });
                (!retiring).then(|| (key.clone(), name.clone()))
            })
            .collect::<BTreeMap<_, _>>()
            .into_iter()
            .collect()
    }

    fn cell_name_prefix(&self, prefix: &[u8]) -> Result<Vec<(NameKey, Name)>> {
        self.raw_names(prefix, None, None)
            .into_iter()
            .map(|(key, mut name)| {
                self.position_name_metadata(&mut name.metadata, false)?;
                Ok((key, name))
            })
            .collect()
    }

    pub(in crate::storage) fn cell_namespace_functions(&self) -> Result<Vec<(NameKey, Name)>> {
        Ok(self
            .raw_names(&[1, 0], None, None)
            .into_iter()
            .filter(|(key, value)| {
                matches!(key, NameKey::Object { .. }) && value.metadata.is_function()
            })
            .collect())
    }

    /// Public object roots on the pinned revision, excluding draft changes.
    pub(crate) fn saved_object_cells(&self) -> Vec<(NameKey, CellId)> {
        self.revision_index.borrow().names.public_object_cells()
    }

    pub(crate) fn cell_names(&self) -> Result<Vec<(NameKey, Name)>> {
        self.cell_name_prefix(&[])
    }

    /// The current binding of `key`. A declaration that its module is
    /// replacing and has not declared again in this execution is not
    /// current: the re-executed module reads what a cold build would.
    pub(crate) fn cell_get_name(&self, key: &NameKey) -> Result<Option<Name>> {
        self.observe_read(|reads| reads.name(key));
        Ok(self
            .cell_stored_name(key)?
            .filter(|value| !self.cell_declaration_retiring(owner(value), key)))
    }

    pub(crate) fn cell_stored_name(&self, key: &NameKey) -> Result<Option<Name>> {
        if !key.builtin() {
            if let Some(value) = self.draft().as_ref().and_then(|draft| draft.names.get(key)) {
                return Ok(value.clone());
            }
        }
        self.cell_saved_name(key)
    }

    pub(crate) fn cell_saved_name(&self, key: &NameKey) -> Result<Option<Name>> {
        let mut value = self.saved_name(key);
        if let Some(value) = &mut value {
            self.position_name_metadata(&mut value.metadata, false)?;
        }
        Ok(value)
    }

    fn saved_name(&self, key: &NameKey) -> Option<Name> {
        self.revision_index
            .borrow()
            .names
            .get(key)
            .cloned()
            .flatten()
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
    fn name_cycle_revisions_cover_empty_ranges() {
        let store = Store::memory().unwrap();
        let family = NameKey::MetricFamily {
            namespace: "demo".into(),
            name: "value".into(),
        };
        let includes = NameKey::NamespaceIncludes {
            namespace: "demo".into(),
        };
        let first = store.watch_cycle_name(&family);
        store.watch_cycle_name(&includes);
        let domain = CellId::fixture("domain");
        store.names_changed(&NameKey::metric("demo", "other", domain));
        assert_eq!(store.cycle_epoch(), first);
        store.names_changed(&NameKey::metric("demo", "value", domain));
        let second = store.cycle_epoch();
        assert_ne!(second, first);
        assert_eq!(store.watch_cycle_name(&family), second);
        assert_eq!(store.watch_cycle_name(&includes), first);
        store.names_changed(&NameKey::Include {
            namespace: "demo".into(),
            view: domain,
        });
        assert_ne!(store.watch_cycle_name(&includes), first);
        assert_eq!(store.watch_cycle_name(&family), second);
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
        let old = NameKey::fixture("shared", "a_old");
        let revision = store.watch_cycle_name(&old);
        store.saved_name_scope("a", false, true).unwrap();
        assert_ne!(store.watch_cycle_name(&old), revision);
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
        assert!(db.result(&cell).unwrap().is_none());
    }
}

impl Store {
    /// Locate the returned local dimension itself, rather than one of its
    /// fields or another dimension with an equal upper type.
    pub(crate) fn displayed_dimension_definition(
        &self,
        path: &str,
        dimension: &CellId,
    ) -> Result<Option<DeclarationLocation>> {
        let path = self.canonical_file_path(path);
        let mut dimension = *dimension;
        loop {
            let mut places = Vec::new();
            for user in self.cell_users(&dimension)? {
                let User::Name { key, .. } = user else {
                    continue;
                };
                let priority = match &key {
                    NameKey::Project(ProjectName::LocalDimension { path: file, .. })
                        if file == &path =>
                    {
                        0
                    }
                    NameKey::Object { .. } => 1,
                    _ => continue,
                };
                if let Some(binding) = self
                    .cell_get_name(&key)?
                    .filter(|binding| binding.cell == dimension)
                {
                    places.extend(
                        binding
                            .metadata
                            .definition()
                            .cloned()
                            .map(|place| (priority, place)),
                    );
                }
            }
            places.sort_by(|(a, x), (b, y)| {
                a.cmp(b).then(x.path.cmp(&y.path)).then(x.line.cmp(&y.line))
            });
            if let Some((_, place)) = places.into_iter().next() {
                return Ok(Some(place));
            }
            let Some(formula) = self.formula(&dimension)? else {
                return Ok(None);
            };
            if !matches!(
                formula.operation,
                Operation::NamedValue { .. }
                    | Operation::PreparedFields(_)
                    | Operation::Interface(_)
            ) {
                return Ok(None);
            }
            let Some(Input::Cell(input)) = formula.inputs.first() else {
                return Ok(None);
            };
            dimension = *input;
        }
    }

    /// Prepared metrics have no publication key. Their source location is
    /// carried by a saved local descriptor of the displayed dimension.
    pub(crate) fn prepared_field_definition(
        &self,
        path: &str,
        dimension: &CellId,
        cell: &CellId,
        name: &str,
    ) -> Result<Option<DeclarationLocation>> {
        let Some(formula) = self.formula(dimension)? else {
            return Ok(None);
        };
        let shown = super::operation::prepared_descriptor(formula, |id| {
            self.formula(id)?
                .ok_or_else(|| "missing prepared formula".into())
        })?;
        let Some(shown) = shown else {
            return Ok(None);
        };
        let path = self.canonical_file_path(path);
        let mut definition: Option<DeclarationLocation> = None;
        for (_, binding) in self.cell_name_prefix(&NameKey::local_dimension_prefix(&path))? {
            let Some(location) = binding.metadata.definition() else {
                continue;
            };
            let Some(formula) = self.formula(&binding.cell)? else {
                continue;
            };
            let fields = super::operation::prepared_descriptor(formula, |id| {
                self.formula(id)?
                    .ok_or_else(|| "missing prepared formula".into())
            })?;
            if fields.is_some_and(|descriptor| {
                descriptor == shown
                    && descriptor
                        .1
                        .iter()
                        .any(|(field, value)| field == name && value == cell)
            }) && definition
                .as_ref()
                .is_none_or(|earlier| location.line < earlier.line)
            {
                definition = Some(location.clone());
            }
        }
        Ok(definition)
    }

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
        if candidates.len() < 2 {
            return Ok(candidates.first().copied());
        }
        // A chained constructor records its intermediate dimensions too.
        // The saved local denotes the final cell, not each constructor on
        // that source line. Remove candidates used by another candidate.
        let mut intermediates = BTreeSet::new();
        for candidate in &candidates {
            let mut pending = vec![*candidate];
            let mut visited = BTreeSet::new();
            while let Some(cell) = pending.pop() {
                if !visited.insert(cell) {
                    continue;
                }
                if let Some(formula) = self.formula(&cell)? {
                    for input in &formula.inputs {
                        if let crate::storage::CellInput::Cell(input) = input {
                            if input != candidate && candidates.contains(input) {
                                intermediates.insert(*input);
                            }
                            pending.push(*input);
                        }
                    }
                }
            }
        }
        candidates.retain(|cell| !intermediates.contains(cell));
        Ok((candidates.len() == 1).then(|| *candidates.first().unwrap()))
    }
}
