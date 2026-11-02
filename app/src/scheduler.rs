//! Cancellation and priority delivery only. Dependency selection belongs to
//! the native graph; this module neither parses imports nor stats modules.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
#[derive(Clone, Default)]
pub(crate) struct Units {
    active: Arc<Mutex<Option<Unit>>>,
    priorities: Arc<Mutex<BTreeMap<PathBuf, Instant>>>,
    wakeup: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
}
struct Unit {
    cancel: Arc<AtomicBool>,
    inputs: BTreeMap<PathBuf, Option<String>>,
    conservative: bool,
}
pub(crate) struct Guard(Units, Arc<AtomicBool>);
impl Drop for Guard {
    fn drop(&mut self) {
        let mut active = self.0.active.lock().unwrap();
        if active
            .as_ref()
            .is_some_and(|u| Arc::ptr_eq(&u.cancel, &self.1))
        {
            active.take();
        }
    }
}
pub(crate) fn module_path(workspace: &crate::workspace::Workspace, name: &str) -> Option<PathBuf> {
    let name = name.replace('.', "/");
    [
        format!("lua/{name}.lua"),
        format!("lua/{name}/init.lua"),
        format!("{name}.lua"),
        format!("{name}/init.lua"),
    ]
    .into_iter()
    .map(|p| workspace.root.join(p))
    .find(|p| p.is_file())
}
impl Units {
    pub(crate) fn on_priority(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        *self.wakeup.lock().unwrap() = Some(wake);
    }
    pub(crate) fn wake(&self) {
        if let Some(wake) = self.wakeup.lock().unwrap().as_ref() {
            wake();
        }
    }
    pub(crate) fn prioritize(&self, path: PathBuf) {
        let now = Instant::now();
        if self
            .priorities
            .lock()
            .unwrap()
            .insert(path, now)
            .is_none_or(|at| now.duration_since(at) > Duration::from_millis(300))
        {
            self.wake();
        }
    }
    pub(crate) fn priority(&self, path: &Path) -> bool {
        let mut pending = self.priorities.lock().unwrap();
        pending.retain(|_, at| at.elapsed() < Duration::from_secs(30));
        pending.contains_key(path)
    }
    pub(crate) fn begin(&self, graph: &serde_json::Value, cancel: Arc<AtomicBool>) -> Guard {
        let inputs = graph["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| {
                Some((
                    PathBuf::from(v["path"].as_str()?),
                    v["hash"].as_str().map(str::to_owned),
                ))
            })
            .collect::<BTreeMap<_, _>>();
        let conservative = graph["conservative"] != false;
        *self.active.lock().unwrap() = Some(Unit {
            cancel: cancel.clone(),
            inputs,
            conservative,
        });
        Guard(self.clone(), cancel)
    }
    pub(crate) fn changed(&self, path: &Path) {
        self.change(path, None);
    }
    pub(crate) fn changed_source(&self, path: &Path, source: Option<&str>) {
        self.change(path, source.map(typeql_protocol::lua::fingerprint));
    }
    fn change(&self, path: &Path, hash: Option<String>) {
        if let Some(unit) = self.active.lock().unwrap().as_ref() {
            if unit.conservative
                || unit
                    .inputs
                    .get(path)
                    .is_some_and(|expected| expected != &hash)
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
    fn cancellation_follows_native_inputs_without_an_import_graph() {
        let units = Units::default();
        let cancel = Arc::new(AtomicBool::new(false));
        let hash = typeql_protocol::lua::fingerprint("return 1");
        let _guard = units.begin(
            &serde_json::json!({"files":[{"path":"/a.lua","hash":hash}],"conservative":false}),
            cancel.clone(),
        );
        units.changed_source(Path::new("/b.lua"), Some("return 2"));
        assert!(!cancel.load(Ordering::Acquire));
        units.changed_source(Path::new("/a.lua"), Some("-- trivia\nreturn 1"));
        assert!(!cancel.load(Ordering::Acquire));
        units.changed_source(Path::new("/a.lua"), Some("return 2"));
        assert!(cancel.load(Ordering::Acquire));
    }
    #[test]
    fn a_new_unit_can_process_the_edit_that_cancelled_its_predecessor() {
        let units = Units::default();
        units.changed_source(Path::new("/a.lua"), Some("return 2"));
        let cancel = Arc::new(AtomicBool::new(false));
        let _guard = units.begin(&serde_json::json!({"files":[{"path":"/a.lua","hash":typeql_protocol::lua::fingerprint("return 1")}],"conservative":false}), cancel.clone());
        assert!(!cancel.load(Ordering::Acquire));
        units.changed_source(Path::new("/a.lua"), Some("return 3"));
        assert!(cancel.load(Ordering::Acquire));
    }
}
