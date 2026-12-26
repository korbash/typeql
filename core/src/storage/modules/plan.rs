//! Schedule saved files and retry calls when their namespace export becomes available.
use super::{CellNameKey, ProjectName, User};
use super::{DeferredCall, ModulePath, ModuleStep, Result, Store};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

type Address = (String, String);

struct Waiting {
    module: ModulePath,
    address: Address,
    call: DeferredCall,
}

#[derive(Default)]
pub(in crate::storage) struct Wave {
    ready: BTreeMap<String, ModulePath>,
    order: VecDeque<String>,
    waiting: BTreeMap<String, Waiting>,
    by_address: BTreeMap<Address, BTreeSet<String>>,
    before: BTreeMap<String, BTreeSet<Address>>,
    published: BTreeSet<String>,
    restorations: BTreeMap<String, String>,
    // The providers each scheduled module called in its saved execution.
    providers: BTreeMap<String, BTreeSet<String>>,
    // Ready modules parked until the provider they are filed under ends its attempt.
    held: BTreeMap<String, Vec<String>>,
    // Modules whose attempt in this wave has ended.
    finished: BTreeSet<String>,
    // Modules that already waited for a restored closure in this wave.
    restored_for: BTreeSet<String>,
    // Scheduled modules whose saved execution is that of another source.
    edited: BTreeSet<String>,
    // Pending providers whose parked readers were started without them.
    released: BTreeSet<String>,
    // Modules whose closures the Lua process held at the last missing one.
    loaded: BTreeSet<String>,
}

impl Wave {
    pub(super) fn prepare(db: &Store, candidates: Vec<ModulePath>) -> Result<Self> {
        let mut wave = Self::default();
        let mut dirty = Vec::new();
        for module in candidates {
            crate::interrupt::check()?;
            let saved = db.module_definition(&module.name)?;
            let source = db.source_record(&module.path)?;
            let exists = source
                .as_ref()
                .is_some_and(|file| file.active_hash.is_some());
            if !exists && saved.is_none() {
                continue;
            }
            if !exists
                || saved.as_ref().is_none_or(|saved| {
                    !saved.executed
                        || saved.source_hash != source.and_then(|file| file.semantic_hash)
                })
            {
                wave.edited.insert(module.name.clone());
                dirty.push(module);
            }
        }
        wave.schedule(db, dirty)?;
        Ok(wave)
    }

    fn schedule(&mut self, db: &Store, mut dirty: Vec<ModulePath>) -> Result<()> {
        let mut added = BTreeSet::new();
        while let Some(module) = dirty.pop() {
            crate::interrupt::check()?;
            if self.pending(&module.name) {
                continue;
            }
            crate::interrupt::count_work(crate::interrupt::WorkKind::ModuleSchedule);
            let name = module.name.clone();
            added.insert(name.clone());
            self.finished.remove(&name);
            self.ready.insert(name.clone(), module);
            self.before
                .entry(name.clone())
                .or_insert(db.module_callable_addresses(&name)?);
            let key = CellNameKey::Project(ProjectName::ModuleReturn(name));
            for user in db.name_users(&key)? {
                if let User::Module(caller) = user {
                    if let Some(row) = db.module_definition(&caller)? {
                        dirty.push(ModulePath {
                            name: caller,
                            path: row.path,
                        });
                    }
                }
            }
        }
        if !added.is_empty() {
            let mut seen = BTreeSet::new();
            for name in &added {
                let mut stack = vec![(name.clone(), false)];
                while let Some((name, expanded)) = stack.pop() {
                    if expanded {
                        self.order.push_back(name);
                    } else if seen.insert(name.clone()) {
                        stack.push((name.clone(), true));
                        if let Some(row) = db.module_definition(&name)? {
                            let providers = row.inputs.callables.into_keys();
                            let providers = providers.collect::<BTreeSet<_>>();
                            stack.extend(
                                providers
                                    .iter()
                                    .rev()
                                    .filter(|provider| added.contains(*provider))
                                    .map(|provider| (provider.clone(), false)),
                            );
                            self.providers.insert(name, providers);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn pending(&self, name: &str) -> bool {
        self.ready.contains_key(name) || self.waiting.contains_key(name)
    }

    pub(super) fn defer(
        &mut self,
        db: &Store,
        module: ModulePath,
        call: DeferredCall,
    ) -> Result<()> {
        let address = (call.namespace.clone(), call.name.clone());
        self.by_address
            .entry(address.clone())
            .or_default()
            .insert(module.name.clone());
        let name = module.name.clone();
        self.waiting.insert(
            name.clone(),
            Waiting {
                module,
                address: address.clone(),
                call: call.clone(),
            },
        );
        if let Some(provider) = call.restore {
            self.loaded = call.loaded.into_iter().collect();
            self.restore(db, provider)?;
            // An edited module called its providers from another source: its
            // new calls ask for their closures one at a time. An unchanged
            // module starts once more with the closures its saved execution
            // ran. A function whose memo is lost needs one more: after a
            // second missing closure every provider it called is restored.
            if !self.edited.contains(&name) {
                let saved = if self.restored_for.insert(name.clone()) {
                    db.module_definition(&name)?
                        .map(|row| row.closures)
                        .unwrap_or_default()
                } else {
                    self.providers.get(&name).cloned().unwrap_or_default()
                };
                self.restore_missing(db, saved)?;
            }
        }
        // The function can be published at this address by another module
        // than the pending one that defines it. That module compares only its
        // own exports when it completes, so it is given this address as well.
        if let Some(key) = db.callable_selected(&address.0, &address.1)? {
            if self.pending(&key.module) {
                self.before.entry(key.module).or_default().insert(address);
            }
        }
        Ok(())
    }

    /// Execute an unchanged provider again to recreate its Lua closures.
    fn restore(&mut self, db: &Store, provider: String) -> Result<()> {
        if self.pending(&provider)
            || self.finished.contains(&provider)
            || self.restorations.contains_key(&provider)
        {
            return Ok(());
        }
        let Some(row) = db.module_definition(&provider)? else {
            return Ok(());
        };
        // The stored version is still valid. Recreate this
        // closure for its requesting call without dirtying readers.
        self.before
            .insert(provider.clone(), db.module_callable_addresses(&provider)?);
        self.restorations.insert(provider.clone(), row.code);
        self.providers
            .insert(provider.clone(), row.inputs.callables.into_keys().collect());
        self.ready.insert(
            provider.clone(),
            ModulePath {
                name: provider.clone(),
                path: row.path,
            },
        );
        // Its saved execution ran the functions of these modules. They are
        // executed first, so the provider itself starts only once.
        self.restore_missing(db, row.closures)?;
        self.order.push_back(provider);
        Ok(())
    }

    fn restore_missing(&mut self, db: &Store, providers: BTreeSet<String>) -> Result<()> {
        for provider in providers {
            if !self.loaded.contains(&provider) {
                self.restore(db, provider)?;
            }
        }
        Ok(())
    }

    pub(super) fn published(&mut self, name: &str) {
        self.published.insert(name.into());
    }

    pub(super) fn refresh_publications(&mut self, db: &Store) -> Result<()> {
        for module in std::mem::take(&mut self.published) {
            // A deferred attempt withdrew its exports only for the wait.
            // Compare them when the module completes or stays unresolved.
            if !self.waiting.contains_key(&module) {
                self.finish(db, &module)?;
            }
        }
        Ok(())
    }

    fn finish(&mut self, db: &Store, module: &str) -> Result<()> {
        self.finished.insert(module.into());
        // The saved row is now the one of this attempt.
        self.edited.remove(module);
        self.released.remove(module);
        for name in self.held.remove(module).unwrap_or_default().into_iter().rev() {
            self.order.push_front(name);
        }
        let before = self.before.remove(module).unwrap_or_default();
        let after = db.module_callable_addresses(module)?;
        let addresses = before.union(&after).cloned().collect::<BTreeSet<_>>();
        let mut dirty = Vec::new();
        if let Some(previous) = self.restorations.get(module) {
            if db.callable_version(module)?.as_ref() != Some(previous) {
                for user in db.name_users(&CellNameKey::Project(ProjectName::ModuleReturn(
                    module.into(),
                )))? {
                    if let User::Module(caller) = user {
                        if let Some(row) = db.module_definition(&caller)? {
                            dirty.push(ModulePath {
                                name: caller,
                                path: row.path,
                            });
                        }
                    }
                }
            }
        }
        for (ns, name) in addresses {
            let selected = db.callable_selected(&ns, &name)?;
            if selected
                .as_ref()
                .is_some_and(|key| self.pending(&key.module))
            {
                continue;
            }
            let address = (ns, name);
            if let Some(key) = &selected {
                for name in self.by_address.remove(&address).unwrap_or_default() {
                    let wait = &self.waiting[&name];
                    if wait
                        .call
                        .restore
                        .as_deref()
                        .is_none_or(|provider| provider == module || provider != key.module)
                    {
                        let wait = self.waiting.remove(&name).unwrap();
                        self.order.push_back(name.clone());
                        self.ready.insert(name, wait.module);
                    } else {
                        self.by_address
                            .entry(address.clone())
                            .or_default()
                            .insert(name);
                    }
                }
            }
            for user in db.name_users(&CellNameKey::object(&address.0, &address.1))? {
                let User::Module(caller) = user else { continue };
                if caller == module || self.pending(&caller) {
                    continue;
                }
                if let Some(row) = db.module_definition(&caller)? {
                    // A caller that failed at this address recorded no function
                    // there: it starts again only when one is published.
                    if row.inputs.calls.get(&address) != Some(&selected) {
                        dirty.push(ModulePath {
                            name: caller,
                            path: row.path,
                        });
                    }
                }
            }
        }
        self.schedule(db, dirty)
    }

    pub(super) fn next(&mut self) -> Option<ModuleStep> {
        loop {
            while let Some(name) = self.order.pop_front() {
                if !self.ready.contains_key(&name) {
                    continue;
                }
                // A provider this module called before has not finished its
                // attempt. Starting now would only stop at that call.
                let provider = self.providers.get(&name).and_then(|providers| {
                    providers.iter().find(|provider| {
                        **provider != name
                            && self.pending(provider)
                            && !self.released.contains(*provider)
                    })
                });
                if let Some(provider) = provider {
                    crate::interrupt::count_work(crate::interrupt::WorkKind::ModuleHolds);
                    self.held.entry(provider.clone()).or_default().push(name);
                    continue;
                }
                return self.ready.remove(&name).map(ModuleStep::Execute);
            }
            // The remaining ready modules wait for each other, or for a
            // provider that cannot start. Their own attempts decide what is
            // unavailable: no reader is parked behind that provider again
            // until its attempt ends.
            let Some((provider, names)) = self.held.pop_first() else {
                break;
            };
            self.released.insert(provider);
            self.order.extend(names);
        }
        let (name, wait) = self.waiting.pop_first()?;
        let readers = self.by_address.get_mut(&wait.address).unwrap();
        readers.remove(&name);
        if readers.is_empty() {
            self.by_address.remove(&wait.address);
        }
        Some(ModuleStep::UnresolvedCall { module: wait.module, call: wait.call })
    }
}
