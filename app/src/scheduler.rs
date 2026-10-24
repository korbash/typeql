//! Cancellation is scoped to the active unit, never to an entire workspace.
use crate::workspace::Workspace;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
#[derive(Clone, Default)]
pub(crate) struct Units(
    Arc<Mutex<Option<Unit>>>,
    Arc<Mutex<BTreeMap<PathBuf, std::time::Instant>>>,
    Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
    Arc<Mutex<BTreeMap<PathBuf, Option<String>>>>,
);
struct Unit {
    cancel: Arc<AtomicBool>,
    inputs: BTreeMap<PathBuf, Option<String>>,
    conservative: bool,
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
pub(crate) fn module_path(workspace: &Workspace, name: &str) -> Option<PathBuf> {
    let name = name.replace('.', "/");
    [
        workspace.root.join(format!("lua/{name}.lua")),
        workspace.root.join(format!("lua/{name}/init.lua")),
        workspace.root.join(format!("{name}.lua")),
        workspace.root.join(format!("{name}/init.lua")),
    ]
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
            if let Some(wake) = self.2.lock().unwrap().as_ref() {
                wake();
            }
        }
    }
    pub(crate) fn priority(&self, path: &Path) -> bool {
        let mut pending = self.1.lock().unwrap();
        pending.retain(|_, at| at.elapsed() < std::time::Duration::from_secs(30));
        pending.contains_key(path)
    }
    pub(crate) fn begin(
        &self,
        workspace: &Workspace,
        path: PathBuf,
        cancel: Arc<AtomicBool>,
        overlays: &serde_json::Value,
    ) -> Guard {
        let mut inputs = BTreeMap::new();
        let buffers = overlays
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| {
                Some((
                    crate::platform::uri_path(b["uri"].as_str()?).ok()?,
                    b["source"].as_str()?.to_owned(),
                ))
            })
            .collect::<BTreeMap<_, _>>();
        let mut todo = vec![path];
        let mut conservative = false;
        while let Some(path) = todo.pop() {
            if inputs.contains_key(&path) {
                continue;
            }
            let source = buffers
                .get(&path)
                .cloned()
                .or_else(|| std::fs::read_to_string(&path).ok());
            inputs.insert(
                path.clone(),
                source.as_deref().map(typeql_protocol::lua::fingerprint),
            );
            if inputs.len() > 2048 {
                conservative = true;
                break;
            }
            let Some(source) = source else {
                conservative = true;
                continue;
            };
            let policy = typeql_protocol::lua::module_policy(&source);
            conservative |= !policy.conservative.is_empty();
            for name in policy.imports {
                if name == "typeql" || name.starts_with("typeql.") {
                    continue;
                }
                match module_path(workspace, &name) {
                    Some(p) => todo.push(p),
                    None => conservative = true,
                }
            }
        }
        // An edit may arrive between units, before there is an active guard
        // to cancel. Reject that obsolete input snapshot before executing it.
        let latest = self.3.lock().unwrap();
        if inputs
            .iter()
            .any(|(path, source)| latest.get(path).is_some_and(|now| now != source))
        {
            cancel.store(true, Ordering::Release);
        }
        *self.0.lock().unwrap() = Some(Unit {
            cancel: cancel.clone(),
            inputs,
            conservative,
        });
        Guard(self.clone(), cancel)
    }
    pub(crate) fn changed(&self, path: &Path) {
        self.changed_source(path, std::fs::read_to_string(path).ok().as_deref());
    }
    pub(crate) fn changed_source(&self, path: &Path, source: Option<&str>) {
        let fingerprint = source.map(typeql_protocol::lua::fingerprint);
        let mut latest = self.3.lock().unwrap();
        latest.insert(path.to_owned(), fingerprint.clone());
        if let Some(unit) = self.0.lock().unwrap().as_ref() {
            if unit.conservative || unit.inputs.get(path).is_some_and(|old| *old != fingerprint) {
                unit.cancel.store(true, Ordering::Release);
            }
        }
    }
}

/// Static project modules in dependency order. Dynamic imports retain the
/// loader's conservative fallback; ordinary editor documents are separate units.
pub(crate) fn project_modules(
    workspace: &Workspace,
    overlays: &serde_json::Value,
) -> Vec<serde_json::Value> {
    let buffers = overlays
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| {
            Some((
                crate::platform::uri_path(b["uri"].as_str()?).ok()?,
                b["source"].as_str()?.to_owned(),
            ))
        })
        .collect::<BTreeMap<_, _>>();
    fn visit(
        workspace: &Workspace,
        name: &str,
        buffers: &BTreeMap<PathBuf, String>,
        seen: &mut std::collections::BTreeSet<String>,
        out: &mut Vec<serde_json::Value>,
    ) {
        if name == "typeql"
            || name.starts_with("typeql.")
            || seen.len() > 4096
            || !seen.insert(name.into())
        {
            return;
        }
        let relative = name.replace('.', "/");
        let path = [
            workspace.root.join(format!("lua/{relative}.lua")),
            workspace.root.join(format!("lua/{relative}/init.lua")),
            workspace.root.join(format!("{relative}.lua")),
            workspace.root.join(format!("{relative}/init.lua")),
        ]
        .into_iter()
        .find(|p| buffers.contains_key(p) || p.is_file());
        let Some(path) = path else { return };
        let source = buffers
            .get(&path)
            .cloned()
            .or_else(|| std::fs::read_to_string(&path).ok())
            .unwrap_or_default();
        let policy = typeql_protocol::lua::module_policy(&source);
        for child in &policy.imports {
            visit(workspace, child, buffers, seen, out);
        }
        out.push(serde_json::json!({"name":name,"path":path,"requires":policy.imports}));
    }
    let mut out = Vec::new();
    visit(
        workspace,
        &workspace.entrypoint,
        &buffers,
        &mut Default::default(),
        &mut out,
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edits_cancel_only_a_unit_whose_semantic_inputs_changed() {
        let root = std::env::temp_dir().join(format!("typeql-unit-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("lua")).unwrap();
        std::fs::write(root.join("lua/a.lua"), "local b=require('b');return b\n").unwrap();
        std::fs::write(root.join("lua/b.lua"), "return 1\n").unwrap();
        let workspace = Workspace {
            root: root.clone(),
            library: root.clone(),
            entrypoint: "a".into(),
        };
        let units = Units::default();
        let cancel = Arc::new(AtomicBool::new(false));
        let guard = units.begin(
            &workspace,
            root.join("lua/a.lua"),
            cancel.clone(),
            &serde_json::json!([]),
        );
        units.changed_source(&root.join("lua/unrelated.lua"), Some("return 2"));
        units.changed_source(&root.join("lua/b.lua"), Some("-- comment\nreturn 1\n"));
        assert!(!cancel.load(Ordering::Acquire));
        units.changed_source(&root.join("lua/b.lua"), Some("return 3\n"));
        assert!(cancel.load(Ordering::Acquire));
        drop(guard);
        let obsolete = Arc::new(AtomicBool::new(false));
        let guard = units.begin(
            &workspace,
            root.join("lua/b.lua"),
            obsolete.clone(),
            &serde_json::json!([]),
        );
        assert!(
            obsolete.load(Ordering::Acquire),
            "edits between units must reject an older snapshot"
        );
        drop(guard);
        let next = Arc::new(AtomicBool::new(false));
        let _guard = units.begin(
            &workspace,
            root.join("lua/b.lua"),
            next.clone(),
            &serde_json::json!([{"uri":crate::platform::file_uri(&root.join("lua/b.lua")),"source":"return 3\n"}]),
        );
        units.changed_source(&root.join("lua/a.lua"), Some("return false"));
        assert!(
            !next.load(Ordering::Acquire),
            "a later independent unit must keep making progress"
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
