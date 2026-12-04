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

pub(in crate::storage) struct Wave {
    ready: BTreeMap<String, ModulePath>,
    order: VecDeque<String>,
    waiting: BTreeMap<String, Waiting>,
    by_address: BTreeMap<Address, BTreeSet<String>>,
    before: BTreeMap<String, BTreeSet<Address>>,
    published: BTreeSet<String>,
    restorations: BTreeMap<String, String>,
}

impl Wave {
    pub(super) fn prepare(db: &Store, candidates: Vec<ModulePath>) -> Result<Self> {
        let mut wave = Self {
            ready: BTreeMap::new(),
            order: VecDeque::new(),
            waiting: BTreeMap::new(),
            by_address: BTreeMap::new(),
            before: BTreeMap::new(),
            published: BTreeSet::new(),
            restorations: BTreeMap::new(),
        };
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
                            stack.extend(
                                row.inputs
                                    .callables
                                    .into_keys()
                                    .rev()
                                    .filter(|provider| added.contains(provider))
                                    .map(|provider| (provider, false)),
                            );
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
        self.published.insert(module.name.clone());
        self.waiting.insert(
            module.name.clone(),
            Waiting {
                module,
                address,
                call: call.clone(),
            },
        );
        if let Some(provider) = call.restore {
            if !self.pending(&provider) && !self.restorations.contains_key(&provider) {
                if let Some(row) = db.module_definition(&provider)? {
                    // The stored version is still valid. Recreate this
                    // closure for its requesting call without dirtying readers.
                    self.before
                        .insert(provider.clone(), db.module_callable_addresses(&provider)?);
                    self.restorations.insert(provider.clone(), row.code);
                    self.order.push_back(provider.clone());
                    self.ready.insert(
                        provider.clone(),
                        ModulePath {
                            name: provider,
                            path: row.path,
                        },
                    );
                }
            }
        }
        Ok(())
    }

    pub(super) fn published(&mut self, name: &str) {
        self.published.insert(name.into());
    }

    pub(super) fn refresh_publications(&mut self, db: &Store) -> Result<()> {
        for module in std::mem::take(&mut self.published) {
            self.finish(db, &module)?;
        }
        Ok(())
    }

    fn finish(&mut self, db: &Store, module: &str) -> Result<()> {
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
                    if row.unavailable_export.as_ref() == Some(&address)
                        || row.inputs.calls.get(&address) != Some(&selected)
                    {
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
        while let Some(name) = self.order.pop_front() {
            if let Some(module) = self.ready.remove(&name) {
                return Some(ModuleStep::Execute(module));
            }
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
