//! Rebuild-local index of the executed require graph. A module that will run
//! has no outgoing edges until its Lua execution records them again.
use super::{ModulePath, ModuleRecord, ModuleStep, Result, Store};
use crate::interrupt::{self, WorkKind};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

type Links = BTreeSet<String>;

pub(in crate::storage) struct Wave {
    root: ModulePath,
    order: HashMap<String, usize>,
    // Both indexes are local to the transaction. The saved rows own the arcs.
    links: HashMap<String, Links>,
    callers: HashMap<String, Links>,
    callable_callers: HashMap<String, Links>,
    live: HashMap<String, usize>,
    inactive: usize,
    known: HashMap<String, String>,
    symbolic: HashSet<String>,
    dirty: HashSet<String>,
    ready: BTreeSet<(usize, String)>,
    running: HashSet<String>,
    completed: HashSet<String>,
}

impl Wave {
    pub(super) fn prepare(db: &Store, root: ModulePath) -> Result<Self> {
        let rows = db.module_records()?;
        let mut wave = Self {
            root,
            order: HashMap::new(),
            links: HashMap::new(),
            callers: HashMap::new(),
            callable_callers: HashMap::new(),
            live: HashMap::new(),
            inactive: 0,
            known: HashMap::new(),
            symbolic: HashSet::new(),
            dirty: HashSet::new(),
            ready: BTreeSet::new(),
            running: HashSet::new(),
            completed: HashSet::new(),
        };
        let mut ordered = HashMap::new();
        let mut cascading = VecDeque::new();
        for row in rows {
            interrupt::check()?;
            interrupt::count_work(WorkKind::ModuleVisits);
            let file = db.source_record(&row.path)?;
            let input_changed = row.inputs != row.inputs.current(db)?;
            let syntax = file.as_ref().is_some_and(|file| !file.syntax.is_empty());
            let source_hash = file.and_then(|file| file.semantic_hash);
            let mut required = row.required.clone().unwrap_or_default();
            required.extend(row.inputs.callables.keys().cloned());
            for name in row.inputs.callables.keys() {
                wave.callable_callers
                    .entry(name.clone())
                    .or_default()
                    .insert(row.name.clone());
            }
            let links: Links = required.iter().cloned().collect();
            for name in &links {
                wave.callers
                    .entry(name.clone())
                    .or_default()
                    .insert(row.name.clone());
            }
            wave.links.insert(row.name.clone(), links);
            ordered.insert(row.name.clone(), required);
            if row.symbolic_output() && !syntax {
                wave.symbolic.insert(row.name.clone());
            }
            if row.required.is_none() || source_hash != row.source_hash || input_changed {
                wave.dirty.insert(row.name.clone());
                cascading.push_back(row.name.clone());
            }
            wave.known.insert(row.name, row.path);
        }
        cascading.extend(
            wave.callers
                .keys()
                .filter(|name| !wave.known.contains_key(*name))
                .cloned(),
        );
        let affected = wave.affected_callers(cascading)?;
        wave.dirty.extend(affected);

        // The saved call order is used only to order dirty reachable siblings.
        let mut stack = vec![wave.root.name.clone()];
        while let Some(name) = stack.pop() {
            interrupt::check()?;
            let rank = wave.order.len();
            if wave.order.contains_key(&name) {
                continue;
            }
            interrupt::count_work(WorkKind::ModuleVisits);
            if let Some(children) = ordered.remove(&name) {
                stack.extend(children.into_iter().rev());
            }
            wave.order.insert(name, rank);
        }
        for name in wave.dirty.iter().cloned().collect::<Vec<_>>() {
            wave.cut(&name);
        }
        if !wave.known.contains_key(&wave.root.name)
            && db
                .source_record(&wave.root.path)?
                .is_some_and(|file| file.active_hash.is_some())
        {
            wave.dirty.insert(wave.root.name.clone());
        }
        wave.inactive = wave.known.len();
        for name in wave.change_reach(vec![wave.root.name.clone()], true)? {
            if let Some(path) = wave.known.get(&name) {
                db.file(path)?;
            }
        }
        Ok(wave)
    }

    fn affected_callers(&self, mut cascading: VecDeque<String>) -> Result<HashSet<String>> {
        let mut affected = HashSet::new();
        let mut seen = HashSet::new();
        while let Some(name) = cascading.pop_front() {
            interrupt::check()?;
            interrupt::count_work(WorkKind::ModuleVisits);
            if !seen.insert(name.clone()) {
                continue;
            }
            let callers = if self.symbolic.contains(&name) {
                &self.callable_callers
            } else {
                &self.callers
            };
            for caller in callers.get(&name).into_iter().flatten() {
                if !self.completed.contains(caller)
                    && !self.running.contains(caller)
                    && affected.insert(caller.clone())
                {
                    cascading.push_back(caller.clone());
                }
            }
        }
        Ok(affected)
    }

    fn cut(&mut self, name: &str) -> Links {
        let old = self.links.remove(name).unwrap_or_default();
        for child in &old {
            if let Some(callers) = self.callers.get_mut(child) {
                callers.remove(name);
            }
            if let Some(callers) = self.callable_callers.get_mut(child) {
                callers.remove(name);
            }
        }
        old
    }

    fn rank(&self, name: &str) -> usize {
        self.order.get(name).copied().unwrap_or(usize::MAX)
    }

    fn enqueue(&mut self, name: &str) {
        if self.dirty.contains(name)
            && !self.running.contains(name)
            && !self.completed.contains(name)
            && self.live.contains_key(name)
        {
            self.ready.insert((self.rank(name), name.into()));
        }
    }

    fn change_reach(&mut self, mut pending: Vec<String>, addition: bool) -> Result<Vec<String>> {
        let mut changed = Vec::new();
        while let Some(name) = pending.pop() {
            interrupt::check()?;
            interrupt::count_work(WorkKind::ModuleVisits);
            let boundary = if addition {
                let count = self.live.entry(name.clone()).or_default();
                *count += 1;
                *count == 1
            } else if let Some(count) = self.live.get_mut(&name) {
                *count -= 1;
                if *count == 0 {
                    self.live.remove(&name);
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if !boundary {
                continue;
            }
            if self.known.contains_key(&name) {
                if addition {
                    self.inactive -= 1;
                } else {
                    self.inactive += 1;
                }
            }
            if addition {
                self.enqueue(&name);
            } else {
                self.ready.remove(&(self.rank(&name), name.clone()));
            }
            if let Some(links) = self.links.get(&name) {
                pending.extend(links.iter().cloned());
            }
            changed.push(name);
        }
        Ok(changed)
    }

    pub(super) fn link(
        &mut self,
        caller: &str,
        required: &str,
        callable: bool,
    ) -> Result<Vec<String>> {
        if callable {
            self.callable_callers
                .entry(required.into())
                .or_default()
                .insert(caller.into());
        }
        if !self
            .links
            .entry(caller.into())
            .or_default()
            .insert(required.into())
        {
            return Ok(Vec::new());
        }
        self.callers
            .entry(required.into())
            .or_default()
            .insert(caller.into());
        if self.live.contains_key(caller) {
            self.change_reach(vec![required.into()], true)
        } else {
            Ok(Vec::new())
        }
    }

    pub(super) fn start(&mut self, name: &str, path: &str) {
        self.remember(name, path);
        self.running.insert(name.into());
        self.ready.remove(&(self.rank(name), name.into()));
    }

    pub(super) fn finish(&mut self, row: &ModuleRecord) -> Result<()> {
        self.remember(&row.name, &row.path);
        self.completed.insert(row.name.clone());
        self.dirty.remove(&row.name);
        self.ready.remove(&(self.rank(&row.name), row.name.clone()));
        // A previous symbolic memo may now produce ordinary data or a
        // failure. Its former consumers then need Lua even without new text.
        if row.symbolic_output() {
            self.symbolic.insert(row.name.clone());
        } else if self.symbolic.remove(&row.name) {
            let affected = self.affected_callers(VecDeque::from([row.name.clone()]))?;
            let mut retired = Vec::new();
            for name in affected {
                if self.dirty.insert(name.clone()) {
                    let old = self.cut(&name);
                    if self.live.contains_key(&name) {
                        retired.extend(old);
                        self.enqueue(&name);
                    }
                }
            }
            self.change_reach(retired, false)?;
        }
        Ok(())
    }

    pub(super) fn leave(&mut self, name: &str) {
        self.running.remove(name);
        self.completed.insert(name.into());
    }

    pub(super) fn dirty(&self, name: &str) -> bool {
        self.dirty.contains(name)
    }

    fn remember(&mut self, name: &str, path: &str) {
        if self.known.insert(name.into(), path.into()).is_none() && !self.live.contains_key(name) {
            self.inactive += 1;
        }
    }

    pub(super) fn awaiting_names(&self) -> bool {
        self.inactive > 0 && (!self.running.is_empty() || !self.completed.is_empty())
    }

    pub(super) fn may_close_cached_cycle(&self, caller: &str, required: &str) -> bool {
        self.known.contains_key(required)
            && !self.dirty.contains(required)
            && !self.completed.contains(required)
            && self
                .callers
                .get(caller)
                .is_some_and(|callers| !callers.is_empty())
            && self
                .links
                .get(caller)
                .is_none_or(|links| !links.contains(required))
    }

    pub(super) fn running_root(&self) -> bool {
        self.running.contains(&self.root.name)
    }

    pub(super) fn rerun(&mut self, name: &str) -> Result<()> {
        if self.dirty.insert(name.into()) {
            let old = self.cut(name);
            if self.live.contains_key(name) {
                self.change_reach(old.into_iter().collect(), false)?;
                self.enqueue(name);
            }
        }
        Ok(())
    }

    pub(in crate::storage) fn dormant(&self, name: &str) -> bool {
        self.known.contains_key(name) && !self.live.contains_key(name)
    }

    pub(super) fn unconfirmed_names(&self, name: &str) -> bool {
        // The source-preparation wave still sees the preceding revision.
        // Suspend Names when Lua actually starts discovering replacements.
        (!self.running.is_empty() || !self.completed.is_empty())
            && (self.dormant(name)
                || (self.known.contains_key(name)
                    && self.dirty.contains(name)
                    && !self.running.contains(name)))
    }

    pub(super) fn retired(&self) -> impl Iterator<Item = &String> {
        self.known.keys().filter(|name| self.dormant(name))
    }

    pub(super) fn next(&mut self) -> Option<ModuleStep> {
        let (_, name) = self.ready.pop_first()?;
        let path = self.known.get(&name).unwrap_or(&self.root.path).clone();
        Some(ModuleStep::Execute(ModulePath { name, path }))
    }
}
