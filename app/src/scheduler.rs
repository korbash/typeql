//! One input inventory per wave; cancellation is scoped to its active unit.
use crate::workspace::Workspace;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
};
#[derive(Clone, Default)]
pub(crate) struct Units(
    Arc<Mutex<Option<Unit>>>,
    Arc<Mutex<BTreeMap<PathBuf, std::time::Instant>>>,
    Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
    // Some(hash) is an open buffer; None means use disk, never a saved disk hash.
    Arc<Mutex<BTreeMap<PathBuf, Option<String>>>>,
    Arc<AtomicU64>,
);
#[derive(Clone)]
struct File {
    path: PathBuf,
    hash: Option<String>,
    imports: Vec<(String, usize)>,
    requires: Vec<String>,
    conservative: bool,
}
struct Inputs {
    files: BTreeSet<usize>,
    conservative: bool,
}
struct Unit {
    cancel: Arc<AtomicBool>,
    inventory: Arc<Vec<File>>,
    inputs: Arc<Inputs>,
}
#[derive(Clone)]
pub(crate) struct ParsedModule {
    stamp: Option<crate::inputs::Stamp>,
    overlay: bool,
    hash: Option<String>,
    policy: Option<typeql_protocol::lua::ModulePolicy>,
}
pub(crate) type ModuleCache = Arc<Mutex<BTreeMap<PathBuf, ParsedModule>>>;
pub(crate) fn seed(cache: &ModuleCache, inventory: &serde_json::Value) {
    use sha2::{Digest, Sha256};
    for row in inventory["modules"].as_array().into_iter().flatten() {
        let Some(path) = row["path"].as_str().map(PathBuf::from) else {
            continue;
        };
        let Some(expected) = row["source_hash"].as_str() else {
            continue;
        };
        let Some(fingerprint) = row["source_fingerprint"].as_str() else {
            continue;
        };
        let stamp = crate::inputs::Stamp::at(&path);
        if cache
            .lock()
            .unwrap()
            .get(&path)
            .is_some_and(|old| !old.overlay && stamp.is_some() && old.stamp == stamp)
        {
            continue;
        }
        let Ok(source) = std::fs::read(&path) else {
            continue;
        };
        if format!("{:x}", Sha256::digest(&source)) != expected
            || crate::inputs::Stamp::at(&path) != stamp
        {
            continue;
        }
        let policy = typeql_protocol::lua::ModulePolicy {
            imports: row["requires"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect(),
            conservative: row["conservative"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect(),
        };
        // A saved descriptor can seed parsing only while its actual byte
        // digest matches. Changed files follow the ordinary parser path.
        cache.lock().unwrap().insert(
            path,
            ParsedModule {
                stamp,
                overlay: false,
                hash: Some(fingerprint.to_owned()),
                policy: Some(policy),
            },
        );
    }
}
/// Files and import closures are loaded at most once in this wave. Recipe calls
/// share integer-indexed closures rather than copying source trees or paths.
pub(crate) struct Wave {
    cache: ModuleCache,
    files: Arc<Vec<File>>,
    paths: BTreeMap<PathBuf, usize>,
    buffers: BTreeMap<PathBuf, String>,
    buffer_hashes: BTreeMap<PathBuf, String>,
    closures: BTreeMap<PathBuf, Arc<Inputs>>,
    validated: BTreeMap<PathBuf, (u64, bool)>,
}
impl Wave {
    #[cfg(test)]
    pub(crate) fn new(overlays: &serde_json::Value) -> Self {
        Self::cached(overlays, Default::default())
    }
    pub(crate) fn cached(overlays: &serde_json::Value, cache: ModuleCache) -> Self {
        let buffers: BTreeMap<_, _> = overlays
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| {
                Some((
                    crate::platform::uri_path(b["uri"].as_str()?).ok()?,
                    b["source"].as_str()?.to_owned(),
                ))
            })
            .collect();
        let buffer_hashes = buffers
            .iter()
            .map(|(p, s)| (p.clone(), typeql_protocol::lua::fingerprint(s)))
            .collect();
        Self {
            cache,
            files: Arc::new(Vec::new()),
            paths: BTreeMap::new(),
            buffers,
            buffer_hashes,
            closures: BTreeMap::new(),
            validated: BTreeMap::new(),
        }
    }
    fn resolve(&self, workspace: &Workspace, name: &str) -> Option<PathBuf> {
        candidates(workspace, name)
            .into_iter()
            .find(|p| self.buffers.contains_key(p) || p.is_file())
    }
    fn add(&mut self, path: PathBuf) -> Option<(usize, bool)> {
        if let Some(&id) = self.paths.get(&path) {
            return Some((id, false));
        }
        if self.files.len() >= 2048 {
            return None;
        }
        let id = self.files.len();
        self.paths.insert(path.clone(), id);
        Arc::make_mut(&mut self.files).push(File {
            path,
            hash: None,
            imports: Vec::new(),
            requires: Vec::new(),
            conservative: true,
        });
        Some((id, true))
    }
    fn load(&mut self, workspace: &Workspace, path: PathBuf) -> Option<usize> {
        let (root, fresh) = self.add(path)?;
        let mut pending = if fresh { vec![root] } else { Vec::new() };
        while let Some(id) = pending.pop() {
            let path = self.files[id].path.clone();
            let overlay = self.buffers.contains_key(&path);
            let stamp = (!overlay)
                .then(|| crate::inputs::Stamp::at(&path))
                .flatten();
            let cached = self
                .cache
                .lock()
                .unwrap()
                .get(&path)
                .filter(|old| {
                    if overlay {
                        old.hash.as_ref() == self.buffer_hashes.get(&path)
                    } else {
                        !old.overlay && stamp.is_some() && old.stamp == stamp
                    }
                })
                .cloned();
            let parsed = cached.unwrap_or_else(|| {
                let source = self
                    .buffers
                    .get(&path)
                    .cloned()
                    .or_else(|| std::fs::read_to_string(&path).ok());
                let parsed = ParsedModule {
                    stamp: stamp.clone(),
                    overlay,
                    hash: self
                        .buffer_hashes
                        .get(&path)
                        .cloned()
                        .or_else(|| source.as_deref().map(typeql_protocol::lua::fingerprint)),
                    policy: source.as_deref().map(typeql_protocol::lua::module_policy),
                };
                if overlay || crate::inputs::Stamp::at(&path) == stamp {
                    self.cache
                        .lock()
                        .unwrap()
                        .insert(path.clone(), parsed.clone());
                }
                parsed
            });
            let hash = parsed.hash;
            let policy = parsed.policy;
            let mut conservative = policy.as_ref().is_none_or(|p| !p.conservative.is_empty());
            let mut imports = Vec::new();
            let requires = policy.map(|p| p.imports).unwrap_or_default();
            for name in &requires {
                if name == "typeql" || name.starts_with("typeql.") {
                    continue;
                }
                match self.resolve(workspace, name).and_then(|p| self.add(p)) {
                    Some((child, fresh)) => {
                        imports.push((name.clone(), child));
                        if fresh {
                            pending.push(child);
                        }
                    }
                    None => conservative = true,
                }
            }
            let file = &mut Arc::make_mut(&mut self.files)[id];
            file.hash = hash;
            file.imports = imports;
            file.requires = requires;
            file.conservative = conservative;
        }
        Some(root)
    }
    fn inputs(&mut self, workspace: &Workspace, path: &Path) -> Arc<Inputs> {
        if let Some(inputs) = self.closures.get(path) {
            return inputs.clone();
        }
        let mut todo: Vec<_> = self.load(workspace, path.to_owned()).into_iter().collect();
        let mut conservative = todo.is_empty();
        let mut files = BTreeSet::new();
        while let Some(id) = todo.pop() {
            if !files.insert(id) {
                continue;
            }
            conservative |= self.files[id].conservative;
            todo.extend(self.files[id].imports.iter().map(|(_, id)| *id));
        }
        let inputs = Arc::new(Inputs {
            files,
            conservative,
        });
        self.closures.insert(path.to_owned(), inputs.clone());
        inputs
    }
    pub(crate) fn modules(&mut self, workspace: &Workspace) -> Vec<serde_json::Value> {
        // SDK bridges are loaded directly by the request VM. They do not
        // publish user Module recipes, including when requested as a root.
        if workspace.entrypoint == "typeql" || workspace.entrypoint.starts_with("typeql.") {
            return Vec::new();
        }
        let Some(path) = self.resolve(workspace, &workspace.entrypoint) else {
            return Vec::new();
        };
        let Some(root) = self.load(workspace, path) else {
            return Vec::new();
        };
        let mut seen = BTreeSet::new();
        let mut todo = vec![(workspace.entrypoint.clone(), root, false)];
        let mut out = Vec::new();
        while let Some((name, id, expanded)) = todo.pop() {
            let file = &self.files[id];
            if expanded {
                out.push(
                    serde_json::json!({"name":name,"path":file.path,"requires":file.requires}),
                );
            } else if seen.insert(name.clone()) {
                todo.push((name, id, true));
                todo.extend(
                    file.imports
                        .iter()
                        .rev()
                        .map(|(name, child)| (name.clone(), *child, false)),
                );
            }
        }
        out
    }
}
pub(crate) struct Guard(Units, Arc<AtomicBool>);
impl Drop for Guard {
    fn drop(&mut self) {
        let mut unit = self.0 .0.lock().unwrap();
        if unit
            .as_ref()
            .is_some_and(|u| Arc::ptr_eq(&u.cancel, &self.1))
        {
            unit.take();
        }
    }
}
fn candidates(workspace: &Workspace, name: &str) -> [PathBuf; 4] {
    let name = name.replace('.', "/");
    [
        workspace.root.join(format!("lua/{name}.lua")),
        workspace.root.join(format!("lua/{name}/init.lua")),
        workspace.root.join(format!("{name}.lua")),
        workspace.root.join(format!("{name}/init.lua")),
    ]
}
pub(crate) fn module_path(workspace: &Workspace, name: &str) -> Option<PathBuf> {
    candidates(workspace, name)
        .into_iter()
        .find(|p| p.is_file())
}
impl Units {
    pub(crate) fn on_priority(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        *self.2.lock().unwrap() = Some(wake);
    }
    pub(crate) fn wake(&self) {
        if let Some(wake) = self.2.lock().unwrap().as_ref() {
            wake();
        }
    }
    pub(crate) fn prioritize(&self, path: PathBuf) {
        let now = std::time::Instant::now();
        let previous = self.1.lock().unwrap().insert(path, now);
        if previous.is_none_or(|at| now.duration_since(at) > std::time::Duration::from_millis(300))
        {
            self.wake();
        }
    }
    pub(crate) fn priority(&self, path: &Path) -> bool {
        let mut pending = self.1.lock().unwrap();
        pending.retain(|_, at| at.elapsed() < std::time::Duration::from_secs(30));
        pending.contains_key(path)
    }
    pub(crate) fn begin(
        &self,
        wave: &mut Wave,
        workspace: &Workspace,
        path: PathBuf,
        cancel: Arc<AtomicBool>,
    ) -> Guard {
        let inputs = wave.inputs(workspace, &path);
        let latest = self.3.lock().unwrap();
        let revision = self.4.load(Ordering::Acquire);
        let valid = match wave.validated.get(&path) {
            Some(&(seen, valid)) if seen == revision => valid,
            _ => {
                let valid = latest.iter().all(|(path, current)| {
                    let id = wave.paths.get(path).filter(|id| inputs.files.contains(id));
                    if id.is_none() && !inputs.conservative {
                        return true;
                    }
                    match current {
                        Some(current) => {
                            wave.buffer_hashes
                                .get(path)
                                .or_else(|| id.and_then(|&id| wave.files[id].hash.as_ref()))
                                == Some(current)
                        }
                        None => !wave.buffers.contains_key(path),
                    }
                });
                wave.validated.insert(path.clone(), (revision, valid));
                valid
            }
        };
        if !valid {
            cancel.store(true, Ordering::Release);
        }
        *self.0.lock().unwrap() = Some(Unit {
            cancel: cancel.clone(),
            inventory: wave.files.clone(),
            inputs,
        });
        Guard(self.clone(), cancel)
    }
    pub(crate) fn changed(&self, path: &Path) {
        let hash = std::fs::read_to_string(path)
            .ok()
            .as_deref()
            .map(typeql_protocol::lua::fingerprint);
        self.change(path, None, hash);
    }
    pub(crate) fn changed_source(&self, path: &Path, source: Option<&str>) {
        let hash = source.map(typeql_protocol::lua::fingerprint);
        self.change(path, hash.clone(), hash);
    }
    fn change(&self, path: &Path, overlay: Option<String>, hash: Option<String>) {
        let mut latest = self.3.lock().unwrap();
        latest.insert(path.to_owned(), overlay);
        self.4.fetch_add(1, Ordering::Release);
        if let Some(unit) = self.0.lock().unwrap().as_ref() {
            if unit.inputs.conservative
                || unit
                    .inputs
                    .files
                    .iter()
                    .any(|&id| unit.inventory[id].path == path && unit.inventory[id].hash != hash)
            {
                unit.cancel.store(true, Ordering::Release);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn module_inventory_keeps_import_names_and_independent_units_can_progress() {
        let root = std::env::temp_dir().join(format!("typeql-unit-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("lua/pkg")).unwrap();
        let a = root.join("lua/a.lua");
        let b = root.join("lua/pkg/init.lua");
        std::fs::write(
            &a,
            "local tq=require('typeql');local b=require('pkg.init');return b",
        )
        .unwrap();
        std::fs::write(&b, "return 1").unwrap();
        let workspace = Workspace {
            root: root.clone(),
            library: root.clone(),
            entrypoint: "a".into(),
        };
        let units = Units::default();
        let overlays =
            serde_json::json!([{"uri":crate::platform::file_uri(&b),"source":"return 2"}]);
        let mut wave = Wave::new(&overlays);
        let modules = wave.modules(&workspace);
        assert_eq!(
            modules
                .iter()
                .map(|m| m["name"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["pkg.init", "a"]
        );
        assert_eq!(
            modules[1]["requires"],
            serde_json::json!(["pkg.init", "typeql"])
        );
        units.changed_source(&b, Some("return 2"));
        let cancel = Arc::new(AtomicBool::new(false));
        let _guard = units.begin(&mut wave, &workspace, b, cancel.clone());
        units.changed_source(&a, Some("return false"));
        assert!(
            !cancel.load(Ordering::Acquire),
            "an unrelated edited importer must not cancel its dependency"
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn closed_disk_changes_do_not_poison_later_waves_and_files_are_loaded_once() {
        let root = std::env::temp_dir().join(format!("typeql-unit-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("lua")).unwrap();
        let a = root.join("lua/a.lua");
        let b = root.join("lua/b.lua");
        std::fs::write(&a, "local b=require('b');return b\n").unwrap();
        std::fs::write(&b, "return 1\n").unwrap();
        let workspace = Workspace {
            root: root.clone(),
            library: root.clone(),
            entrypoint: "a".into(),
        };
        let units = Units::default();
        let mut wave = Wave::new(&serde_json::json!([]));
        let cancel = Arc::new(AtomicBool::new(false));
        let guard = units.begin(&mut wave, &workspace, a.clone(), cancel.clone());
        units.changed_source(&root.join("unrelated.lua"), Some("return 0"));
        units.changed_source(&b, Some("-- trivia\nreturn 1\n"));
        assert!(!cancel.load(Ordering::Acquire));
        drop(guard);
        // The open buffer is still return 1. A new unit in this wave must
        // reuse its inventory rather than rereading the newer disk payload.
        std::fs::write(&b, "return 4\n").unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let guard = units.begin(&mut wave, &workspace, a.clone(), cancel.clone());
        assert!(!cancel.load(Ordering::Acquire));
        units.changed_source(&b, Some("return 3\n"));
        assert!(cancel.load(Ordering::Acquire));
        drop(guard);
        // The wave keeps its original inventory even if the disk changes. A
        // unit does not do new I/O or parsing for every replayed recipe.
        for _ in 0..100 {
            let c = Arc::new(AtomicBool::new(false));
            let _g = units.begin(&mut wave, &workspace, a.clone(), c.clone());
            assert!(c.load(Ordering::Acquire));
        }
        assert_eq!(wave.files.len(), 2);
        units.changed(&b); // close: release the overlay, do not remember disk 4
        std::fs::write(&b, "return 5\n").unwrap();
        let mut next = Wave::new(&serde_json::json!([]));
        let c = Arc::new(AtomicBool::new(false));
        let _g = units.begin(&mut next, &workspace, a, c.clone());
        assert!(!c.load(Ordering::Acquire));
        assert_eq!(
            next.files[next.paths[&b]].hash,
            Some(typeql_protocol::lua::fingerprint("return 5\n"))
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn parsed_module_cache_observes_disk_edits_overlays_and_buffer_close() {
        let root =
            std::env::temp_dir().join(format!("typeql-module-cache-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("lua")).unwrap();
        let path = root.join("lua/a.lua");
        std::fs::write(&path, "return 1").unwrap();
        let workspace = Workspace {
            root: root.clone(),
            library: root.clone(),
            entrypoint: "a".into(),
        };
        let cache = ModuleCache::default();
        let mut first = Wave::cached(&serde_json::json!([]), cache.clone());
        first.modules(&workspace);
        std::fs::write(&path, "return 2").unwrap();
        let mut next = Wave::cached(&serde_json::json!([]), cache.clone());
        next.modules(&workspace);
        assert_ne!(first.files[0].hash, next.files[0].hash);
        let mut overlay = Wave::cached(
            &serde_json::json!([{"uri":crate::platform::file_uri(&path),"source":"return 3"}]),
            cache.clone(),
        );
        overlay.modules(&workspace);
        assert_eq!(
            overlay.files[0].hash,
            Some(typeql_protocol::lua::fingerprint("return 3"))
        );
        let mut closed = Wave::cached(&serde_json::json!([]), cache);
        closed.modules(&workspace);
        assert_eq!(closed.files[0].hash, next.files[0].hash);
        std::fs::remove_dir_all(root).unwrap();
    }
}
