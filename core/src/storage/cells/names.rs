//! Current name candidates; immutable formula history is stored separately.
use super::*;
use serde_json::json;
use std::collections::BTreeMap;
const ERRORS: &str = "@error/";
fn error_namespace(module: &str) -> String {
    format!("{ERRORS}{module}")
}
fn owner(value: &Name) -> &str {
    value.metadata["declared_by"].as_str().unwrap_or("")
}
fn same_candidate(a: &Name, b: &Name) -> bool {
    a.cell == b.cell && owner(a) == owner(b)
}
fn cells(values: &[Name]) -> BTreeSet<CellId> {
    values.iter().map(|value| value.cell.clone()).collect()
}
fn unique(scope: &str, name: &str, values: Vec<Name>) -> Result<Option<Name>> {
    if cells(&values).len() > 1 {
        return Err(crate::CoreError::Invalid(format!(
            "ambiguous name {scope}.{name}"
        )));
    }
    // Identical immutable CellIds prove identical semantic domains/results.
    // Location/doc are candidate presentation, never another domain authority.
    Ok(values.into_iter().next())
}
#[derive(Default)]
pub(in crate::storage) struct Draft {
    pub(in crate::storage) depth: usize,
    pub(in crate::storage) wave: bool,
    pending_modules: BTreeSet<String>,
    // Old public keys awaiting the existing execution scope completion.
    retiring: BTreeMap<(String,bool),BTreeSet<NameKey>>,
    modules_replaced: std::collections::HashSet<String>,
    factories_replaced: std::collections::HashSet<String>,
    // Sparse single-binding overrides; None removes a key.
    names: BTreeMap<(String, String), Option<Name>>,
    exports: BTreeMap<String, BTreeSet<NameKey>>,
    pub(in crate::storage) barrier_reads: BTreeMap<String, BTreeSet<super::users::ModuleRead>>,
    changes: BTreeSet<(String, String)>,
}
impl Store {
    pub(crate) fn saved_name_context(&self) -> Option<(String, bool)> {
        self.saved_name_owner.borrow().clone()
    }
    /// An error/declaration owner alone (for example --run) is not a model
    /// execution frame. Only the local saved wave owns ModuleUser subscriptions.
    pub(crate) fn saved_model_context(&self)->Option<(String,bool)> {
        self.name_draft.borrow().as_ref().filter(|draft|draft.wave)?;
        self.saved_name_context()
    }
    pub(crate) fn cell_declaration_retiring(&self,module:&str,key:&NameKey)->bool {
        self.name_draft.borrow().as_ref().is_some_and(|draft|draft.retiring.iter().any(|((owner,_),keys)|owner==module && keys.contains(key)))
    }
    pub(crate) fn cell_check_export(&self,namespace:&str,name:&str,_cell:Option<&CellId>,reference:&Value)->Result<Option<Name>> {
        let key=NameKey::stored(namespace,name);
        let Some(candidate)=self.cell_name(namespace,name)? else {return Ok(None)};
        if self.saved_name_context().is_some_and(|(module,_)|owner(&candidate)==module && self.cell_declaration_retiring(&module,&key)) {return Ok(None);}
        if reference.is_string() && candidate.metadata["declaration_ref"]==*reference {return Ok(Some(candidate));}
        Err(format!("duplicate export {namespace}.{name}").into())
    }
    pub(crate) fn cell_check_metric_declaration(&self,key:&crate::semantic_plan::identity::MetricDeclKey,domain:&CellId)->Result<()> {
        self.cell_check_export(&key.namespace,&key.storage_name(),None,&Value::Null)?;
        if self.cell_equal_metric_candidate(key,domain)?.is_some() {
            return Err(format!("duplicate metric domain {}.{}",key.namespace,key.name).into());
        }
        Ok(())
    }
    pub(crate) fn cell_equal_metric_candidate(&self,key:&crate::semantic_plan::identity::MetricDeclKey,domain:&CellId)->Result<Option<Name>> {
        use crate::semantic_plan::domains::Domain;
        let Some(domain)=self.cell_dimension_domain(domain)? else {return Ok(None)};
        let mut sets=crate::sets::Engine::default();
        let mut fetch=|id:&CellId|Ok((self.cell_formula(id)?.ok_or("missing declaration domain formula")?,self.cell_result_required(id)?));
        for (name,candidate) in self.cell_metric_family(&key.namespace,&key.name)? {
            let existing=NameKey::stored(&key.namespace,&name);
            if self.saved_name_context().is_some_and(|(module,_)|owner(&candidate)==module && self.cell_declaration_retiring(&module,&existing)) {
                continue;
            }
            if existing==key.name_key() {return Ok(Some(candidate));}
            let (formula,value)=fetch(&candidate.cell)?;
            if let Some(previous)=Domain::metric(&formula,&value,&mut fetch)? {
                if domain.equivalent(&mut sets,&previous)? {return Ok(Some(candidate));}
            }
        }
        Ok(None)
    }
    pub(crate) fn cell_dimension_domain(&self,cell:&CellId)->Result<Option<crate::semantic_plan::domains::Domain>> {
        let mut fetch=|id:&CellId|Ok((self.cell_formula(id)?.ok_or("missing declaration domain formula")?,self.cell_result_required(id)?));
        let (formula,value)=fetch(cell)?;
        crate::semantic_plan::domains::Domain::dimension(&formula,&value,&mut fetch)
    }
    pub(crate) fn cell_check_dimension_declaration(&self,namespace:&str,name:&str,reference:&Value)->Result<()> {
        self.cell_check_export(namespace,name,None,reference).map(|_|())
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
        Ok(())
    }
    pub(crate) fn saved_name_scope(
        &self,
        module: &str,
        factory: bool,
        replace: bool,
    ) -> Result<()> {
        // Retain old candidates until this execution replaces their key or
        // finishes. A barrier midway through Lua must not publish the temporary
        // absence of declarations that have not executed yet. All scopes share
        // the rebuild's outer transaction.
        let (first, replace_errors) = {
            let mut current = self.name_draft.borrow_mut();
            if let Some(draft) = current.as_mut().filter(|draft| draft.wave) {
                let errors = !draft.modules_replaced.contains(module)
                    && !draft.factories_replaced.contains(module);
                if replace {
                    if factory {draft.factories_replaced.insert(module.into());} else {draft.modules_replaced.insert(module.into());}
                    if !factory {draft.pending_modules.remove(module);}
                }
                let first=replace;
                (first, errors)
            } else {
                (false, false)
            }
        };
        if first {
            self.cell_replace_module_reads(module, factory)?;
            let keys = self.cell_module_export_keys(module)?;
            if let Some(draft) = self.name_draft.borrow_mut().as_mut() {
                draft.exports.entry(module.into()).or_default();
            }
            for key in keys {
                let values=self.cell_candidates(&key.namespace,&key.storage_name())?;
                let own=values.iter().filter(|value|owner(value)==module).collect::<Vec<_>>();
                let phase=|value: &&Name| (value.metadata["declaration_phase"]=="factory")==factory;
                if own.iter().any(phase) && !own.iter().any(|value|!phase(value)) {
                    if let Some(keys)=self.name_draft.borrow_mut().as_mut().and_then(|draft|draft.exports.get_mut(module)) {keys.remove(&key);}
                }
                // Calls remain rooted until this wave knows which calls were
                // actually used, including memo hits. No temporary cache miss.
                if key
                    .namespace
                    .starts_with(crate::storage::calls::CACHE_PREFIX)
                {
                    continue;
                }
                if own.iter().any(phase) {
                    if let Some(draft)=self.name_draft.borrow_mut().as_mut() {
                        draft.retiring.entry((module.into(),factory)).or_default().insert(key);
                    }
                }
            }
            if replace_errors {
                for (name, _) in self.cell_members(&error_namespace(module))? {
                    self.cell_unbind(&error_namespace(module), &name)?;
                }
            }
        }
        *self.saved_name_owner.borrow_mut() = Some((module.into(), factory));
        Ok(())
    }
    pub(crate) fn saved_name_scope_finish(&self, module: &str, factory: bool) -> Result<Vec<NameKey>> {
        // Only completion proves that the remaining keys were not redeclared;
        // remove this module/phase's candidates while preserving other owners.
        let keys=self.name_draft.borrow_mut().as_mut().and_then(|draft|draft.retiring.remove(&(module.into(),factory))).unwrap_or_default();
        for key in &keys {
            let mut values=self.cell_candidates(&key.namespace,&key.storage_name())?;
            values.retain(|value|owner(value)!=module || (value.metadata["declaration_phase"]=="factory")!=factory);
            self.cell_replace_candidates(&key.namespace,&key.storage_name(),values)?;
        }
        let mut changed=keys;
        if let Some(draft)=self.name_draft.borrow().as_ref() {changed.extend(draft.exports.get(module).into_iter().flatten().cloned());}
        Ok(changed.into_iter().collect())
    }
    pub(crate) fn saved_name_failure(&self, module: &str, factory: bool) -> Result<()> {
        for key in self.cell_module_export_keys(module)? {
            if key.namespace.starts_with(ERRORS) {continue;}
            let mut values = self.cell_candidates(&key.namespace,&key.storage_name())?;
            values.retain(|value| {
                owner(value) != module
                    || factory && value.metadata["declaration_phase"] != "factory"
            });
            self.cell_replace_candidates(&key.namespace,&key.storage_name(), values)?;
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
    pub(crate) fn cell_module_exports(&self, module: &str) -> Result<Vec<NameKey>> {
        self.cell_module_export_keys(module)?
            .into_iter()
            .filter_map(
                |key| match self.cell_candidates(&key.namespace,&key.storage_name()) {
                    Ok(values) if values.iter().any(|value| owner(value) == module) => {
                        Some(Ok(key))
                    }
                    Ok(_) => None,
                    Err(error) => Some(Err(error)),
                },
            )
            .collect()
    }
    /// Publish only staged keys into the same outer writer transaction.
    /// Public readers still pin the previous committed revision.
    pub(crate) fn cell_sync_draft_roots(&self) -> Result<()> {
        let current = self.name_draft.borrow();
        let Some(draft) = current.as_ref() else {
            return Ok(());
        };
        for key in &draft.changes {
            self.cell_store_candidates(
                &key.0,
                &key.1,
                draft.names.get(key).and_then(Option::as_ref).map(std::slice::from_ref).unwrap_or(&[]),
            )?;
        }
        Ok(())
    }
    pub(crate) fn take_cell_name_changes(&self) -> Result<BTreeSet<NameKey>> {
        let mut current = self.name_draft.borrow_mut();
        let Some(draft) = current.as_mut() else {
            return Ok(BTreeSet::new());
        };
        // A Name can return to its initial binding after new users observed an
        // intermediate binding. Reselect touched keys; the selector cuts off
        // unchanged users from their current checked inputs.
        let mut changed=std::mem::take(&mut draft.changes).into_iter().map(|(namespace,name)|NameKey::stored(&namespace,&name)).collect::<BTreeSet<_>>();
        changed.extend(changed.clone().into_iter().filter(|key|key.domain.is_some()).map(|key|NameKey{domain:Some("*".into()),..key}));
        Ok(changed)
    }
    pub(crate) fn saved_names_end(&self) {
        self.saved_name_owner.borrow_mut().take();
    }
    pub(crate) fn take_composition_projections(&self) -> Vec<u64> {
        std::mem::take(&mut *self.composition_projections.borrow_mut())
            .into_iter()
            .collect()
    }
    pub(crate) fn cell_names_begin(&self) {
        let mut current = self.name_draft.borrow_mut();
        current.get_or_insert_with(Draft::default).depth += 1;
    }
    pub(crate) fn cell_names_active(&self) -> bool {self.name_draft.borrow().is_some()}
    pub(crate) fn cell_queue_module_users(&self, modules: impl IntoIterator<Item=String>) {
        // This transient frontier is consumed by the current rebuild. The
        // durable subscriptions remain solely in cells.users/names.users.
        if let Some(draft)=self.name_draft.borrow_mut().as_mut() {draft.pending_modules.extend(modules);}
    }
    pub(crate) fn cell_ack_module_work(&self,module:&str) {
        if let Some(draft)=self.name_draft.borrow_mut().as_mut() {draft.pending_modules.remove(module);}
    }
    pub(crate) fn cell_take_module_users(&self) -> BTreeSet<String> {
        self.name_draft.borrow_mut().as_mut().map(|draft|std::mem::take(&mut draft.pending_modules)).unwrap_or_default()
    }
    pub(crate) fn cell_names_outermost(&self) -> bool { self.name_draft.borrow().as_ref().is_some_and(|draft|draft.depth==1) }
    pub(crate) fn cell_names_prepare(&self) -> Result<()> {
        let unfinished={let current=self.name_draft.borrow();let draft=current.as_ref().ok_or("no name publication")?;
            if draft.depth==1 {draft.retiring.keys().cloned().collect::<Vec<_>>()} else {vec![]}};
        for (module,factory) in unfinished {self.saved_name_scope_finish(&module,factory)?;}
        let retired={let current=self.name_draft.borrow();let draft=current.as_ref().ok_or("no name publication")?;
            if draft.depth==1 {draft.modules_replaced.iter().filter(|module|!draft.factories_replaced.contains(*module)).cloned().collect::<Vec<_>>()} else {vec![]}};
        // The entry module may have been loaded before its factory runs. Only
        // final publication proves that a previously executed factory is absent.
        for module in retired {
            self.cell_replace_module_reads(&module,true)?;
            for key in self.cell_module_export_keys(&module)? {
                let mut values=self.cell_candidates(&key.namespace,&key.storage_name())?;
                values.retain(|value|owner(value)!=module || value.metadata["declaration_phase"]!="factory");
                self.cell_replace_candidates(&key.namespace,&key.storage_name(),values)?;
            }
        }
        let retiring = {
            let current = self.name_draft.borrow();
            let draft = current.as_ref().ok_or("no name publication")?;
            if draft.depth != 1 {
                Vec::new()
            } else {
                draft
                    .modules_replaced
                    .iter()
                    .map(|module| (module.clone(), false))
                    .chain(
                        draft
                            .factories_replaced
                            .iter()
                            .filter(|module| !draft.modules_replaced.contains(*module))
                            .map(|module| (module.clone(), true)),
                    )
                    .map(|(module, factory)| {
                        let used = draft.exports.get(&module).cloned().unwrap_or_default();
                        (module, factory, used)
                    })
                    .collect::<Vec<_>>()
            }
        };
        for (module, factory, used) in retiring {
            for key in self.module_export_names(&module)? {
                if !key
                    .namespace
                    .starts_with(crate::storage::calls::CACHE_PREFIX)
                    || used.contains(&key)
                {
                    continue;
                }
                let mut values = self.cell_candidates(&key.namespace,&key.storage_name())?;
                values.retain(|value| {
                    owner(value) != module
                        || factory && value.metadata["declaration_phase"] != "factory"
                });
                self.cell_replace_candidates(&key.namespace,&key.storage_name(), values)?;
            }
        }

        Ok(())
    }
    pub(crate) fn cell_names_finish(&self) -> Result<Vec<u64>> {
        self.cell_names_prepare()?;
        let draft = {
            let mut current = self.name_draft.borrow_mut();
            let draft = current.as_mut().ok_or("no name publication")?;
            draft.depth -= 1;
            if draft.depth != 0 {
                return Ok(Vec::new());
            }
            current.take().unwrap()
        };
        for key in &draft.changes {
            self.cell_store_candidates(
                &key.0,
                &key.1,
                draft.names.get(key).and_then(Option::as_ref).map(std::slice::from_ref).unwrap_or(&[]),
            )?;
        }
        for (module, reads) in draft.barrier_reads {
            self.module_save_barrier_reads(&module, reads.into_iter().collect())?;
        }
        for (module, keys) in draft.exports {
            let mut published = self
                .module_export_names(&module)?
                .into_iter()
                .collect::<BTreeSet<_>>();
            published.extend(keys);
            let published = published
                .into_iter()
                .filter_map(
                    |key| match self.cell_candidates(&key.namespace,&key.storage_name()) {
                        Ok(values) if values.iter().any(|value| owner(value) == module) => {
                            Some(Ok(key))
                        }
                        Ok(_) => None,
                        Err(error) => Some(Err(error)),
                    },
                )
                .collect::<Result<Vec<_>>>()?;
            self.module_save_exports(&module, published)?;
        }
        Ok(self.take_composition_projections())
    }
    pub(crate) fn cell_bind(&self, scope: &str, name: &str, value: &Name) -> Result<()> {
        let mut value = value.clone();
        if scope != "@sdk" && value.metadata.get("declared_by").is_none() {
            if !value.metadata.is_object() {
                value.metadata = json!({});
            }
            if let Some((module, factory)) = self.saved_name_owner.borrow().as_ref() {
                value.metadata["declared_by"] = json!(module);
                value.metadata["declaration_phase"] =
                    json!(if *factory { "factory" } else { "module" });
            }
        }
        if self.cell_formula(&value.cell)?.is_none() {
            return Err("name without a formula cell".into());
        }
        if name == "*"
            && !self
                .cell_candidates(scope, name)?
                .iter()
                .any(|old| old.cell == value.cell)
        {
            if let Some(facade) = value.metadata["facade"].as_u64() {
                self.composition_projections.borrow_mut().insert(facade);
            }
        }
        let key=NameKey::stored(scope,name);
        let factory=value.metadata["declaration_phase"]=="factory";
        let replace=self.name_draft.borrow_mut().as_mut().and_then(|draft|draft.retiring.get_mut(&(owner(&value).into(),factory))).is_some_and(|keys|keys.remove(&key));
        if replace {
            let mut values=self.cell_candidates(scope,name)?;
            values.retain(|old|owner(old)!=owner(&value) || (old.metadata["declaration_phase"]=="factory")!=factory);
            self.cell_replace_candidates(scope,name,values)?;
        }
        let previous=self.cell_name(scope,name)?;
        if let Some(previous)=previous {
            if previous.cell==value.cell && !scope.starts_with('@') && value.metadata.get("export_definition").is_none() {
                // Internal projection replay preserves the declaration and its owner.
                self.capture_name(scope,name,&previous);
                return Ok(());
            }
            if previous.cell!=value.cell && !scope.starts_with('@') && name!="*" {
                self.cell_check_export(scope,name,Some(&value.cell),&value.metadata["declaration_ref"])?;
            }
        }
        self.capture_name(scope, name, &value);
        if scope != "@sdk" && !scope.starts_with(ERRORS) && !owner(&value).is_empty() {
            if let Some(draft) = self.name_draft.borrow_mut().as_mut() {
                draft
                    .exports
                    .entry(owner(&value).into())
                    .or_default()
                    .insert(NameKey::stored(scope,name));
            }
        }
        self.cell_replace_candidates(scope,name,vec![value])
    }
    /// The retained composition adapter updates one internal metadata slot;
    /// this is not public declaration insertion or global Cell replacement.
    pub(crate) fn cell_bind_composition(&self, scope: &str, value: &Name) -> Result<()> {
        let key = NameKey {domain:None,
            namespace: scope.into(),
            name: "*".into(),
        };
        let previous = self.cell_candidates(scope, "*")?;
        match previous.as_slice() {
            [] => self.cell_bind(scope, "*", value),
            [previous] => {
                let mut current = previous.clone();
                current.cell = value.cell.clone();
                for (name, value) in value.metadata.as_object().into_iter().flatten() {
                    current.metadata[name] = value.clone();
                }
                // Explicitly preserve even an unowned internal slot; a refresh
                // from another execution must not infer that execution's owner.
                current.metadata["declared_by"] = json!(owner(previous));
                self.cell_retarget_candidate(&key, owner(previous), &previous.cell, &value.cell)?;
                self.cell_bind(scope, "*", &current)
            }
            _ => Err(crate::CoreError::Internal(
                "composition metadata has multiple candidate owners".into(),
            )),
        }
    }
    pub(in crate::storage) fn cell_update_name_metadata(&self, key: &NameKey, values: Vec<Name>) -> Result<()> {
        self.cell_replace_candidates(&key.namespace,&key.storage_name(), values)
    }
    fn cell_replace_candidates(
        &self,
        scope: &str,
        name: &str,
        values: Vec<Name>,
    ) -> Result<()> {
        if values.len()>1 {return Err(crate::CoreError::Internal(format!("multiple bindings for {scope}.{name}")));}
        // Replayed publication is not a mutation. Compare against the current
        // draft, so real intermediate changes remain touched even if reversed.
        if canonical_key(&self.cell_candidates(scope,name)?)?==canonical_key(&values)? {return Ok(());}
        if scope != "@sdk" {
            if let Some(draft) = self.name_draft.borrow_mut().as_mut() {
                let key = (scope.into(), name.into());
                draft.changes.insert(key.clone());
                draft.names.insert(key, values.into_iter().next());
                return Ok(());
            }
        }
        self.cell_store_candidates(scope, name, &values)
    }
    /// A locator addresses an existing candidate: its CellId is the incoming
    /// cells.users key, and key/declared_by are the user value. No new entity.
    pub(in crate::storage) fn cell_current_metric_key(&self,key:&NameKey,cell:&CellId)->Result<NameKey> {
        if key.domain.is_none() || key.domain.as_deref()==Some("*") {return Ok(key.clone());}
        let mut fetch=|id:&CellId|Ok((self.cell_formula(id)?.ok_or("missing candidate formula")?,self.cell_result_required(id)?));
        let (formula,value)=fetch(cell)?;
        let domain=crate::semantic_plan::domains::Domain::metric(&formula,&value,&mut fetch)?;
        Ok(match domain {Some(domain)=>NameKey{domain:Some(domain.key()?),..key.clone()},None=>key.clone()})
    }
    /// A candidate that collided during a prior wave can move when its
    /// destination is vacated, even if its own formula did not change.
    pub(crate) fn cell_repair_metric_keys(&self, changed: &BTreeSet<NameKey>) -> Result<BTreeSet<NameKey>> {
        let mut pending = changed.iter().filter(|key| key.domain.as_deref().is_some_and(|domain| domain != "*")).cloned().collect::<BTreeSet<_>>();
        let mut repaired = BTreeSet::new();
        while let Some(vacancy) = pending.pop_first() {
            if !self.cell_candidates(&vacancy.namespace, &vacancy.storage_name())?.is_empty() {
                continue;
            }
            for (name, candidate) in self.cell_metric_family(&vacancy.namespace, &vacancy.name)? {
                let key = NameKey::stored(&vacancy.namespace, &name);
                let module = owner(&candidate);
                if self.cell_declaration_retiring(module, &key) || self.cell_current_metric_key(&key, &candidate.cell)? != vacancy {
                    continue;
                }
                if self.cell_retarget_candidate(&key, module, &candidate.cell, &candidate.cell)? {
                    repaired.extend([key.clone(), vacancy.clone()]);
                    pending.insert(key);
                    break;
                }
            }
        }
        Ok(repaired)
    }
    pub(crate) fn cell_retarget_candidate(
        &self,
        key: &NameKey,
        module: &str,
        old: &CellId,
        new: &CellId,
    ) -> Result<bool> {
        let mut values = self.cell_candidates(&key.namespace,&key.storage_name())?;
        let Some(index) = values
            .iter()
            .position(|value| &value.cell == old && owner(value) == module)
        else {
            return Ok(false);
        };
        let mut candidate = values.remove(index);
        candidate.cell = new.clone();
        let target=self.cell_current_metric_key(key,new)?;
        if target!=*key && self.cell_candidates(&target.namespace,&target.storage_name())?.is_empty() {
            // Both keys are staged in the same Name transaction. Keep the owned
            // candidate and its refcount, and retire the previous exact key.
            self.cell_bind(&target.namespace,&target.storage_name(),&candidate)?;
            self.cell_replace_candidates(&key.namespace,&key.storage_name(),values)?;
            return Ok(true);
        }
        // An occupied target remains an explicit family registration conflict;
        // retain this rejected candidate for diagnostics and repair.
        if !values.iter().any(|value| same_candidate(value, &candidate)) {
            values.push(candidate);
        }
        self.cell_replace_candidates(&key.namespace,&key.storage_name(), values)?;
        Ok(true)
    }
    pub(crate) fn cell_remove_candidate(&self,key:&NameKey,module:&str,cell:&CellId)->Result<()> {
        let mut values=self.cell_candidates(&key.namespace,&key.storage_name())?;
        values.retain(|value|value.cell!=*cell || owner(value)!=module);
        self.cell_replace_candidates(&key.namespace,&key.storage_name(),values)
    }
    fn cell_store_candidates(&self, scope: &str, name: &str, values: &[Name]) -> Result<()> {
        let previous = self.cell_previous_candidates(scope, name)?;
        if canonical_key(&previous)? == canonical_key(values)? {
            return Ok(());
        }
        let key = NameKey::stored(scope,name);
        if scope==crate::storage::bindings::BINDING_NAMES && values.is_empty() {self.physical_remove(name)?;}
        if !scope.starts_with('@') && name!="*" {
            for old in &previous {
                if !values.iter().any(|value|owner(value)==owner(old)) {self.remove_name_region(&key,owner(old))?;}
            }
            for value in values {self.record_name_region(&key,value)?;}
        }
        for value in values {
            if let Some(source)=&value.source {
                if !previous.iter().any(|old|old.source.as_ref()==Some(source) && owner(old)==owner(value)) {self.cell_add_user(&Input::Name(source.clone()),&User::Name{key:key.clone(),declared_by:owner(value).into()})?;}
            }
        }
        for old in &previous {
            if let Some(source)=&old.source {
                if !values.iter().any(|value|value.source.as_ref()==Some(source) && owner(value)==owner(old)) {self.cell_remove_user(&Input::Name(source.clone()),&User::Name{key:key.clone(),declared_by:owner(old).into()})?;}
            }
        }
        // The candidate user is its sole reference. No second root increment.
        // Add before release so retarget collisions preserve the target cell.
        for value in values
            .iter()
            .filter(|value| !previous.iter().any(|old| same_candidate(old, value)))
        {
            if self.cell_formula(&value.cell)?.is_none() {
                return Err("name without a formula cell".into());
            }
            self.cell_add_user(
                &Input::Cell(value.cell.clone()),
                &User::Name {
                    key: key.clone(),
                    declared_by: owner(value).into(),
                },
            )?;
        }
        for old in previous
            .iter()
            .filter(|old| !values.iter().any(|value| same_candidate(old, value)))
        {
            self.cell_remove_user(
                &Input::Cell(old.cell.clone()),
                &User::Name {
                    key: key.clone(),
                    declared_by: owner(old).into(),
                },
            )?;
        }
        let key = NameKey::stored(scope, name).storage_key();
        let mut stored=values.first().cloned();
        if let Some(value)=stored.as_mut() {self.position_definition(&mut value.metadata,true)?;}
        let data = stored.as_ref().map(codec::candidate).transpose()?;
        self.write(|tx| {
            if scope==crate::scope::FILE_SCOPES {
                let mut table=tx.open_table(FILE_SCOPES).map_err(|e|crate::CoreError::Storage(e.to_string()))?;
                if let Some(data)=&data {table.insert(name,data.as_slice()).map_err(|e|crate::CoreError::Storage(e.to_string()))?;}
                else {table.remove(name).map_err(|e|crate::CoreError::Storage(e.to_string()))?;}
            } else {
                let mut table=tx.open_table(CELL_NAMES).map_err(|e|crate::CoreError::Storage(e.to_string()))?;
                if let Some(data)=&data {table.insert(key.as_slice(),data.as_slice()).map_err(|e|crate::CoreError::Storage(e.to_string()))?;}
                else {table.remove(key.as_slice()).map_err(|e|crate::CoreError::Storage(e.to_string()))?;}
            }
            self.row_writes.set(self.row_writes.get() + 1);
            self.row_write_bytes
                .set(self.row_write_bytes.get() + data.as_ref().map_or(0, Vec::len) as u64);
            self.changed.set(true);
            Ok(())
        })
    }
    pub(crate) fn cell_bind_error(&self, name: &str, mut value: Name) -> Result<()> {
        let current = self
            .saved_name_owner
            .borrow()
            .as_ref()
            .map(|(module, _)| module.clone());
        let explicit = value.metadata["declared_by"].as_str().filter(|module| !module.is_empty());
        let module = if let Some(module) = explicit {
            module.to_owned()
        } else if let Some(module) = current {
            module
        } else {
            // During graph-only recomputation there is no executing Lua module.
            // Recover the operation's owner from its existing Name candidates,
            // matching diagnostic context so an unrelated CSE alias cannot
            // accidentally acquire another module's error.
            let mut owners = BTreeSet::new();
            for user in self.cell_users(&value.cell)? {
                let User::Name { key, declared_by } = user else { continue };
                if declared_by.is_empty() { continue; }
                for candidate in self.cell_candidates(&key.namespace,&key.storage_name())? {
                    if value.metadata["diagnostic"].is_object()
                        && candidate.cell == value.cell && owner(&candidate) == declared_by
                        && (candidate.metadata["definition"] == value.metadata["diagnostic"]
                            || candidate.metadata["diagnostic"] == value.metadata["diagnostic"])
                    {
                        owners.insert(declared_by.clone());
                    }
                }
            }
            if owners.len() != 1 {
                return Err(crate::CoreError::Internal(
                    "error result has no unambiguous module owner".into(),
                ));
            }
            owners.pop_first().unwrap()
        };
        value.metadata["declared_by"] = json!(module);
        self.cell_bind(&error_namespace(&module), name, &value)
    }
    pub(crate) fn cell_publish_module_cycle(&self,module:&str,metadata:&Value)->Result<()> {
        use crate::semantic_plan::values::{Completed,StaticType,Value as OwnedValue};
        let cause=format!("cyclic module barrier dependency {module}");
        let cell=self.cell_put(&Formula{operation:"error".into(),inputs:vec![],literals:json!(cause)})?;
        self.cell_complete(&cell,&Completed::new(OwnedValue::Error(cause),StaticType::Error)?)?;
        let diagnostic=metadata.get("definition").or_else(||metadata.get("diagnostic")).filter(|v|v.is_object()).cloned().unwrap_or_else(||json!({}));
        self.cell_publish_error(&cell,&json!({"declared_by":module,"diagnostic":diagnostic}),"","failure")
    }
    /// A diagnostic is an ordinary Name user of the erroneous operation.
    /// Location and owner remain metadata; no error recipe or reverse index.
    pub(crate) fn cell_publish_error(&self, cell:&CellId, metadata:&Value, scope:&str, name:&str)->Result<()> {
        // Memo locators retain recipes, not current user declarations. Live
        // public Names and actual construction users publish the same cause.
        if scope.starts_with(super::super::calls::CACHE_PREFIX) {return Ok(())}
        if !matches!(self.cell_result_required(cell)?.value,crate::semantic_plan::values::Value::Error(_)) {return Ok(())}
        let mut cycle_metrics=BTreeSet::new();
        let mut pending=vec![cell.clone()];let mut seen=BTreeSet::new();
        let cause=match self.cell_result_required(cell)?.value {crate::semantic_plan::values::Value::Error(cause)=>cause,_=>return Ok(())};
        while let Some(input)=pending.pop() {
            if !seen.insert(input.clone()) {continue;}
            let formula=self.cell_formula(&input)?.ok_or("diagnostic without original formula")?;
            if let Some(condition)=formula.literals["lookup"].get("condition") {
                let condition:crate::semantic_plan::saved::SelectionCondition=serde_json::from_value(condition.clone()).map_err(|error|crate::CoreError::Internal(error.to_string()))?;
                if condition.message()==cause {cycle_metrics.extend(condition.metrics());}
            }
            for input in formula.inputs {if let Input::Cell(input)=input {
                if matches!(self.cell_result_required(&input)?.value,crate::semantic_plan::values::Value::Error(ref input_cause) if input_cause==&cause) {pending.push(input);}
            }}
        }
        let mut conflicts=Vec::new();
        let formula=self.cell_formula(cell)?.ok_or("error without a formula")?;
        if let Some(condition)=formula.literals["lookup"].get("condition") {
            if let crate::semantic_plan::saved::SelectionCondition::RejectedNameConflict{conflicts:groups}=serde_json::from_value(condition.clone()).map_err(|e|crate::CoreError::Internal(e.to_string()))? {
                for group in groups {for key in group.bindings {
                    if let Some(binding)=self.cell_name(&key.namespace,&key.storage_name())? {
                        if binding.metadata["definition"].is_object() {let mut place=binding.metadata["definition"].clone();place["name"]=json!(format!("{}.{}",key.namespace,key.name));conflicts.push(place);}
                    }
                }}
            }
        }
        let mut diagnostic=metadata.get("diagnostic").or_else(||metadata.get("definition")).cloned().unwrap_or(Value::Null);
        if !cycle_metrics.is_empty() && diagnostic.is_object() {
            let mut places=Vec::new();
            for key in &cycle_metrics {
                for (name,candidate) in self.cell_members(&key.namespace)? {
                    let binding=NameKey::stored(&key.namespace,&name);
                    if binding.name!=key.name {continue;}
                    let domain=match binding.domain {
                        Some(domain)=>Some(domain),
                        None=>crate::semantic_plan::saved::Evaluator::metric_shape(&candidate.cell,|id|Ok((self.cell_formula(id)?.ok_or("missing diagnostic candidate")?,self.cell_result_required(id)?)))?
                            .map(|shape|shape.domain.hash()).transpose()?,
                    };
                    let rejected=self.cell_formula(&candidate.cell)?.and_then(|formula|formula.literals["lookup"].get("condition").cloned()).map(serde_json::from_value::<crate::semantic_plan::saved::SelectionCondition>).transpose().map_err(|e|crate::CoreError::Internal(e.to_string()))?.is_some_and(|condition|condition.metrics().contains(key));
                    if !rejected && domain.as_ref()!=Some(&key.domain) {continue;}
                    if candidate.metadata["definition"].is_object() {let mut place=candidate.metadata["definition"].clone();place["name"]=json!(format!("{}.{}",key.namespace,key.name));places.push(place);}
                }
                if key.namespace==scope && key.name==name {diagnostic["metric"]=json!(format!("{scope}.{name}"));}
            }
            diagnostic["related"]=json!(places);
        }
        if formula.operation=="metric-family" {
            let key:NameKey=serde_json::from_value(formula.literals.clone()).map_err(|e|crate::CoreError::Invalid(e.to_string()))?;
            let origins = if let Some(groups) = formula.literals["groups"].as_object() {
                let mut origins = Vec::new();
                for (name, members) in groups {
                    let family = format!("{}.{}", key.namespace, name);
                    if cause == format!("duplicate metric domain {family}") || cause.starts_with(&format!("incompatible metric domains {family}:")) {
                        origins = serde_json::from_value(members.clone()).map_err(|error| crate::CoreError::Internal(error.to_string()))?;
                        break;
                    }
                }
                origins
            } else {
                self.cell_selector_bindings(&key)?.iter().map(|binding|NameKey::stored(&key.namespace,&binding.name)).collect()
            };
            for origin in origins {
                if let Some(candidate)=self.cell_name(&origin.namespace,&origin.storage_name())? {
                    if candidate.metadata["definition"].is_object() {let mut place=candidate.metadata["definition"].clone();place["name"]=json!(format!("{}.{}",origin.namespace,origin.name));conflicts.push(place);}
                }
            }
        }
        if !conflicts.is_empty() {
            for input in &formula.inputs {if let Input::Name(key)=input {
                if key.namespace==crate::scope::FILE_SCOPES {
                    for scope in self.cell_candidates(&key.namespace,&key.storage_name())? {
                        for import in scope.metadata["import_locations"].as_array().into_iter().flatten() {if import["definition"].is_object() {let mut place=import["definition"].clone();place["name"]=json!(format!("tq.use({})",import["namespace"].as_str().unwrap_or("")));conflicts.push(place);}}
                    }
                }else if key.name.starts_with("@include/") {
                    for include in self.cell_candidates(&key.namespace,&key.storage_name())? {if include.metadata["definition"].is_object() {conflicts.push(include.metadata["definition"].clone());}}
                }
            }}
        }
        if !conflicts.is_empty() && diagnostic.is_object() {diagnostic["related"]=json!(&conflicts);}
        if conflicts.is_empty() && cycle_metrics.is_empty() && metadata["related"].is_array() && diagnostic.is_object() {diagnostic["related"]=metadata["related"].clone();}
        if !diagnostic.is_object() {return Ok(())}
        let key=format!("{}:{:x}",cell.0,Sha256::digest(canonical_key(&diagnostic)?));
        let mut metadata=metadata.clone();metadata["diagnostic"]=diagnostic;metadata["scope"]=json!(scope);metadata["name"]=json!(name);
        self.cell_bind_error(&key,Name{source:None,cell:cell.clone(),metadata})
    }
    fn cell_error_names(&self) -> Result<Vec<(String, String, Name)>> {
        self.cell_name_prefix(ERRORS.as_bytes())
    }
    pub(crate) fn cell_unbind(&self, scope: &str, name: &str) -> Result<()> {
        self.cell_replace_candidates(scope, name, Vec::new())
    }
    pub(crate) fn cell_error_message(&self, binding: &Name) -> Result<String> {
        match self.cell_result_required(&binding.cell)?.value {
            crate::semantic_plan::values::Value::Error(cause) => Ok(cause),
            _ => Err("error name without an error result".into()),
        }
    }
    pub(crate) fn cell_errors(&self, path: Option<&str>) -> Result<Value> {
        let mut diagnostics = BTreeMap::new();
        for (_, _, binding) in self.cell_error_names()? {
            let mut diagnostic = binding.metadata["diagnostic"].clone();
            if diagnostic.is_object() && path.is_none_or(|path| diagnostic["path"] == path) {
                diagnostic["message"] = json!(self.cell_error_message(&binding)?);
                diagnostics.insert(canonical_key(&diagnostic)?, diagnostic);
            }
        }
        Ok(Value::Array(diagnostics.into_values().collect()))
    }
    /// One selector source for leaf candidates and namespace range facts.
    /// '*' is an unbound names.users subscription, never a copied catalogue Cell.
    pub(crate) fn cell_selector_bindings(&self,key:&NameKey)->Result<Vec<crate::semantic_plan::saved::NameBinding>> {
        let rows=if key.domain.as_deref()==Some("*") {self.cell_metric_family(&key.namespace,&key.name)?.into_iter().map(|(name,value)|crate::semantic_plan::saved::NameBinding{name,cell:value.cell,source:value.source}).collect::<Vec<_>>()}else if key.name=="*" {self.cell_members(&key.namespace)?.into_iter().map(|(name,value)|crate::semantic_plan::saved::NameBinding{name,cell:value.cell,source:value.source}).collect::<Vec<_>>()}else {self.cell_candidates(&key.namespace,&key.storage_name())?.into_iter().map(|value|crate::semantic_plan::saved::NameBinding{name:key.name.clone(),cell:value.cell,source:value.source}).collect()};
        Ok(rows.into_iter().collect::<BTreeSet<_>>().into_iter().collect())
    }
    fn cell_metric_family(&self,namespace:&str,name:&str)->Result<Vec<(String,Name)>> {
        let prefix = format!("{namespace}\0{name}\0").into_bytes();
        Ok(self.cell_name_prefix(&prefix)?.into_iter().map(|(_,name,value)|(name,value)).collect())
    }
    pub(crate) fn cell_members(&self, scope: &str) -> Result<Vec<(String, Name)>> {
        let prefix = format!("{scope}\0").into_bytes();
        Ok(self
            .cell_name_prefix(&prefix)?
            .into_iter()
            .map(|(_, name, value)| (name, value))
            .collect())
    }
    fn cell_name_prefix(&self, prefix: &[u8]) -> Result<Vec<(String, String, Name)>> {
        // Name components are UTF-8, so 0xff is above every possible suffix.
        let mut upper = prefix.to_vec();
        upper.push(0xff);
        self.cell_name_range(prefix, &upper)
    }
    fn cell_name_range(&self, lower: &[u8], upper: &[u8]) -> Result<Vec<(String, String, Name)>> {
        let mut names = BTreeMap::<_, Option<Name>>::new();
        for (scope, name, value) in self.cell_saved_range(lower, upper)? {
            names.insert((scope, name),Some(value));
        }
        if let Some(draft) = self.name_draft.borrow().as_ref() {
            for (key, values) in &draft.names {
                let encoded = NameKey::stored(&key.0, &key.1).storage_key();
                if lower <= encoded.as_slice() && encoded.as_slice() < upper {
                    names.insert(key.clone(), values.clone());
                }
            }
        }
        Ok(names
            .into_iter()
            .flat_map(|((scope, name), values)| {
                values
                    .into_iter()
                    .map(move |value| (scope.clone(), name.clone(), value))
            })
            .collect())
    }
    fn cell_saved_range(&self, lower: &[u8], upper: &[u8]) -> Result<Vec<(String, String, Name)>> {
        read!(self, tx, {
            let table = tx
                .open_table(CELL_NAMES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut rows = Vec::new();
            for item in table
                .range(lower..upper)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let (key, data) = item.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let key = std::str::from_utf8(key.value()).map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let (scope, name) = key.split_once('\0').ok_or("invalid name key")?;
                let mut value = codec::read_candidate(data.value())?;
                self.position_definition(&mut value.metadata,false)?;
                rows.push((scope.into(), name.into(), value));
            }
            // Scopes use the same mutable subscription identity but have one
            // canonical path-keyed row, never a duplicate in Names.
            let scope_prefix=format!("{}\0",crate::scope::FILE_SCOPES).into_bytes();
            let mut scope_upper=scope_prefix.clone();scope_upper.push(0xff);
            if lower<scope_upper.as_slice() && scope_prefix.as_slice()<upper {
                for row in tx.open_table(FILE_SCOPES).map_err(|e|crate::CoreError::Storage(e.to_string()))?
                    .iter().map_err(|e|crate::CoreError::Storage(e.to_string()))? {
                    let (path,data)=row.map_err(|e|crate::CoreError::Storage(e.to_string()))?;
                    let key=NameKey::stored(crate::scope::FILE_SCOPES,path.value()).storage_key();
                    if lower<=key.as_slice() && key.as_slice()<upper {
                        let mut value=codec::read_candidate(data.value())?;
                        self.position_definition(&mut value.metadata,false)?;
                        rows.push((crate::scope::FILE_SCOPES.into(),path.value().into(),value));
                    }
                }
            }
            Ok(rows)
        })
    }
    pub(crate) fn cell_names(&self) -> Result<Vec<(String, String, Name)>> {
        self.cell_name_prefix(&[])
    }
    pub(crate) fn cell_candidates(&self, scope: &str, name: &str) -> Result<Vec<Name>> {
        if scope != "@sdk" {
            if let Some(values) = self
                .name_draft
                .borrow()
                .as_ref()
                .and_then(|draft| draft.names.get(&(scope.into(), name.into())))
            {
                return Ok(values.iter().cloned().collect());
            }
        }
        self.cell_previous_candidates(scope, name)
    }
    pub(crate) fn cell_name(&self, scope: &str, name: &str) -> Result<Option<Name>> {
        unique(scope, name, self.cell_candidates(scope, name)?)
    }
    pub(crate) fn cell_previous_name(&self, scope: &str, name: &str) -> Result<Option<Name>> {
        unique(scope, name, self.cell_previous_candidates(scope, name)?)
    }
    pub(in crate::storage) fn cell_previous_candidates(
        &self,
        scope: &str,
        name: &str,
    ) -> Result<Vec<Name>> {
        let key = NameKey::stored(scope, name).storage_key();
        let mut values: Option<Name>=read!(self, tx, {
            if scope==crate::scope::FILE_SCOPES {
                tx.open_table(FILE_SCOPES).map_err(|e|crate::CoreError::Storage(e.to_string()))?
                    .get(name).map_err(|e|crate::CoreError::Storage(e.to_string()))?
                    .map(|data|codec::read_candidate(data.value())).transpose()
            } else {
                tx.open_table(CELL_NAMES).map_err(|e|crate::CoreError::Storage(e.to_string()))?
                    .get(key.as_slice()).map_err(|e|crate::CoreError::Storage(e.to_string()))?
                    .map(|data|codec::read_candidate(data.value())).transpose()
            }
        })?;
        if let Some(value)=values.as_mut() {self.position_definition(&mut value.metadata,false)?;}
        Ok(values.into_iter().collect())
    }
}

#[cfg(test)]
mod saved_wave_tests {
    use super::*;
    #[test]
    fn errors_outside_execution_use_the_matching_candidate_owner_never_a_filepath() {
        let store=Store::memory().unwrap();
        let cell=store.cell_put(&Formula{operation:"error".into(),inputs:vec![],literals:json!("cause")}).unwrap();
        store.cell_complete(&cell,&super::test_result(json!({"error":"cause"}))).unwrap();
        for (module,path) in [("owner","/owner.lua"),("unrelated","/other.lua")] {
            store.cell_bind("shared",module,&Name{source:None,cell:cell.clone(),metadata:json!({"declared_by":module,"definition":{"path":path,"line":3}})}).unwrap();
        }
        store.cell_bind_error("cause",Name{source:None,cell:cell.clone(),metadata:json!({"diagnostic":{"path":"/owner.lua","line":3}})}).unwrap();
        let errors=store.cell_members("@error/owner").unwrap();
        assert_eq!(errors.len(),1);
        assert_eq!(errors[0].1.metadata["declared_by"],"owner");
        assert!(store.cell_members("@error/unrelated").unwrap().is_empty());
        assert!(store.cell_members("@error//owner.lua").unwrap().is_empty());
        let error=store.cell_bind_error("orphan",Name{source:None,cell:cell.clone(),metadata:json!({"diagnostic":{"path":"/absent.lua","line":1}})}).unwrap_err();
        assert!(matches!(error,crate::CoreError::Internal(_)),"{error}");
        assert!(store.cell_members("@error//absent.lua").unwrap().is_empty());
        let error=store.cell_bind_error("no_context",Name{source:None,cell:cell.clone(),metadata:json!({})}).unwrap_err();
        assert!(matches!(error,crate::CoreError::Internal(_)),"{error}");
        store.cell_bind("shared","ambiguous",&Name{source:None,cell:cell.clone(),metadata:json!({"declared_by":"another","definition":{"path":"/owner.lua","line":3}})}).unwrap();
        let error=store.cell_bind_error("ambiguous",Name{source:None,cell,metadata:json!({"diagnostic":{"path":"/owner.lua","line":3}})}).unwrap_err();
        assert!(matches!(error,crate::CoreError::Internal(_)),"{error}");
    }
    fn module(store: &Store, name: &str, value: Option<u64>) {
        let id = store
            .selected_id(Role::Definition, &format!("module:{name}"))
            .unwrap();
        store
            .save(
                Role::Definition,
                &id,
                &crate::storage::facade::Definition::Module {
                    display_dimension: None,
                    display_view: None,
                    name: name.into(),
                    path: format!("/{name}.lua"),
                    code: "test".into(),
                    exports: vec![],
                    barrier_reads: vec![],
                    requires: vec![],
                    value,
                    conservative: vec![],
                },
            )
            .unwrap();
    }

    #[test]
    fn executing_a_module_replaces_all_its_errors_and_preserves_other_modules() {
        let store = Store::memory().unwrap();
        let cell = store
            .cell_put(&Formula {
                operation: "error".into(),
                inputs: vec![],
                literals: json!("original cause"),
            })
            .unwrap();
        store
            .cell_complete(
                &cell,
                &super::test_result(json!({"error":"original cause"})),
            )
            .unwrap();
        let binding = Name {source:None,
            cell: cell.clone(),
            metadata: json!({"scope":"Item","name":"broken","diagnostic":{"path":"shared.lua"}}),
        };
        store.saved_names_begin("entry").unwrap();
        for module in ["a", "b"] {
            store.saved_name_scope(module, false, true).unwrap();
            store.cell_bind_error("first", binding.clone()).unwrap();
            store.cell_bind_error("second", binding.clone()).unwrap();
        }
        // The factory of a module executed earlier in this same wave must
        // retain errors already produced by that module body.
        store.saved_name_scope("a", true, true).unwrap();
        assert_eq!(store.cell_members("@error/a").unwrap().len(), 2);
        store.saved_names_end();
        store.cell_names_finish().unwrap();
        store.commit().unwrap();
        store.start_command().unwrap();
        store.saved_names_begin("entry").unwrap();
        store.saved_name_scope("a", true, true).unwrap();
        assert!(store.cell_members("@error/a").unwrap().is_empty());
        assert_eq!(store.cell_members("@error/b").unwrap().len(), 2);
        assert_eq!(
            Some(store.cell_error_message(&store.cell_members("@error/b").unwrap()[0].1).unwrap()).as_deref(),
            Some("original cause")
        );
        store.cell_bind_error("replacement", binding).unwrap();
        store.saved_names_end();
        store.cell_names_finish().unwrap();
        store.commit().unwrap();
        store.start_command().unwrap();
        assert_eq!(store.cell_members("@error/a").unwrap().len(), 1);
        assert!(store
            .cell_name("@error/a", "replacement")
            .unwrap()
            .is_some());
        assert_eq!(store.cell_members("@error/b").unwrap().len(), 2);
    }
    #[test]
    fn saved_wave_ownership_preserves_other_modules_and_new_top_level_names() {
        let store = Store::memory().unwrap();
        let cell = store
            .cell_put(&Formula {
                operation: "literal".into(),
                inputs: vec![],
                literals: json!(1),
            })
            .unwrap();
        let value = Name {source:None,
            cell: cell.clone(),
            metadata: json!({"definition":{"path":"shared_helper.lua","line":1}}),
        };
        for name in ["a", "b"] {
            if store
                .find_selected_id(Role::Definition, &format!("module:{name}"))
                .unwrap()
                .is_none()
            {
                module(&store, name, None);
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
        assert!(store.cell_name("shared", "a_old").unwrap().is_some());
        assert!(store.cell_name("shared", "a_factory_old").unwrap().is_some());
        store.saved_name_scope_finish("a",false).unwrap();
        store.saved_name_scope_finish("a",true).unwrap();
        assert!(store.cell_name("shared", "a_old").unwrap().is_none());
        assert!(store
            .cell_name("shared", "a_factory_old")
            .unwrap()
            .is_none());
        assert_eq!(
            store.cell_name("shared", "b").unwrap().unwrap().metadata["declared_by"],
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
        let returned = db.allocate().unwrap();
        db.save(
            Role::Definition,
            &returned,
            &crate::storage::facade::Definition::Literal { value: json!(true) },
        )
        .unwrap();
        let id = db.selected_id(Role::Definition, "module:consumer").unwrap();
        db.save(
            Role::Definition,
            &id,
            &crate::storage::facade::Definition::Module {
                display_dimension: None,
                display_view: None,
                name: "consumer".into(),
                path: "/consumer.lua".into(),
                code: "test".into(),
                exports: vec![],
                barrier_reads: vec![],
                requires: vec![],
                value: Some(returned),
                conservative: vec![],
            },
        )
        .unwrap();
        let cell = db
            .cell_put(&Formula {
                operation: "literal".into(),
                inputs: vec![],
                literals: json!(1),
            })
            .unwrap();
        db.cell_complete(&cell, &super::test_result(json!(1)))
            .unwrap();
        db.saved_names_begin("entry").unwrap();
        db.saved_name_scope("consumer", false, true).unwrap();
        db.cell_bind(
            "Item",
            "total",
            &Name {source:None,
                cell: cell.clone(),
                metadata: json!({}),
            },
        )
        .unwrap();
        db.cell_names_finish().unwrap();
        db.saved_names_end();
        assert_eq!(
            db.module_export_names("consumer").unwrap(),
            vec![NameKey {domain:None,
                namespace: "Item".into(),
                name: "total".into()
            }]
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
