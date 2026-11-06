//! Saved-model lifetime is independent of editor request cancellation.
use crate::{engine_host::Host, inputs::Stamp, worker::Worker, workspace::Workspace};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex, OnceLock, Weak,
    },
    thread::JoinHandle,
    time::Duration,
};

type Listener = Arc<dyn Fn(Value) + Send + Sync>;
#[derive(Default)]
struct Status {
    ready: bool,
    error: Option<String>,
    building: bool,
    builds: u64,
    modules: std::collections::BTreeSet<String>,
    completed_modules: std::collections::BTreeSet<String>,
    available_modules: std::collections::BTreeSet<String>,
    module_failures: std::collections::BTreeMap<String, String>,
    listeners: HashMap<u64, Listener>,
}
struct Shared {
    status: Mutex<Status>,
    inputs: Mutex<BTreeMap<PathBuf, Option<Stamp>>>,
    wake: Arc<Condvar>,
    stop: AtomicBool,
    events: std::sync::atomic::AtomicU64,
}
pub struct ModelBuilder {
    pub host: Host,
    workspace: Workspace,
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
    remote: Option<crate::workspace_owner::Client>,
    model_inputs: Option<Value>,
    version_snapshot: Mutex<Option<crate::inputs::Snapshot>>,
}
static PROJECTS: OnceLock<Mutex<HashMap<PathBuf, Weak<ModelBuilder>>>> = OnceLock::new();
pub struct Subscription {
    shared: Weak<Shared>,
    id: u64,
    remote: Option<(crate::local_transport::Stream, JoinHandle<()>)>,
}
impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.upgrade() {
            shared.status.lock().unwrap().listeners.remove(&self.id);
        }
        if let Some((stream, thread)) = self.remote.take() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
            let _ = thread.join();
        }
    }
}
impl ModelBuilder {
    pub fn shared(workspace: Workspace) -> Result<Arc<Self>, String> {
        let mut projects = PROJECTS.get_or_init(Default::default).lock().unwrap();
        projects.retain(|_, model| model.strong_count() > 0);
        if let Some(model) = projects
            .get(&workspace.root)
            .and_then(Weak::upgrade)
            .filter(|model| model.is_alive())
        {
            return Ok(model);
        }
        let model = if cfg!(test) {
            Self::owned(workspace)?
        } else {
            workspace.verify()?;
            let remote = crate::workspace_owner::Client::connect(&workspace)?;
            Arc::new(Self {
                host: Host::remote(remote.clone()),
                workspace,
                shared: Arc::new(Shared {
                    status: Default::default(),
                    inputs: Default::default(),
                    wake: Default::default(),
                    stop: AtomicBool::new(false),
                    events: Default::default(),
                }),
                thread: Mutex::new(None),
                remote: Some(remote),
                model_inputs: None,
                version_snapshot: Default::default(),
            })
        };
        projects.insert(model.workspace.root.clone(), Arc::downgrade(&model));
        Ok(model)
    }
    pub(crate) fn owned(workspace: Workspace) -> Result<Arc<Self>, String> {
        Self::owned_with_inputs(workspace, None)
    }
    pub(crate) fn owned_with_inputs(
        workspace: Workspace,
        model_inputs: Option<Value>,
    ) -> Result<Arc<Self>, String> {
        workspace.verify()?;
        let host = Host::start_owned_with_inputs(workspace.clone(), model_inputs.clone())?;
        let shared = Arc::new(Shared {
            status: Mutex::new(Status::default()),
            inputs: Mutex::new(BTreeMap::new()),
            wake: Arc::new(Condvar::new()),
            stop: AtomicBool::new(false),
            events: std::sync::atomic::AtomicU64::new(0),
        });
        let weak = Arc::downgrade(&shared);
        *host.input_listener.lock().unwrap() = Some(Arc::new(move || {
            if let Some(shared) = weak.upgrade() {
                wake(&shared);
            }
        }));
        let run = shared.clone();
        let worker_host = host.clone();
        let project = workspace.clone();
        let worker_inputs = model_inputs.clone();
        let thread = std::thread::Builder::new()
            .name("typeql-model-builder".into())
            .spawn(move || manage(project, worker_host, run, worker_inputs))
            .map_err(|e| e.to_string())?;
        let model = Arc::new(Self {
            host,
            workspace,
            shared,
            thread: Mutex::new(Some(thread)),
            remote: None,
            model_inputs,
            version_snapshot: Default::default(),
        });
        Ok(model)
    }
    pub(crate) fn model_inputs(&self) -> Option<&Value> {
        self.model_inputs.as_ref()
    }
    pub(crate) fn register_owner(self: &Arc<Self>) {
        PROJECTS
            .get_or_init(Default::default)
            .lock()
            .unwrap()
            .insert(self.workspace.root.clone(), Arc::downgrade(self));
    }
    pub fn subscribe(&self, listener: Listener) -> Subscription {
        if let Some(remote) = &self.remote {
            let connection = remote
                .open("subscribe", Value::Null)
                .and_then(|stream| {
                    let mut reader =
                        std::io::BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
                    let thread = std::thread::spawn(move || {
                        while let Ok(Some(message)) = crate::protocol::read_message(&mut reader) {
                            listener(message);
                        }
                    });
                    Ok((stream, thread))
                })
                .ok();
            return Subscription {
                shared: Weak::new(),
                id: 0,
                remote: connection,
            };
        }
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (building, ready, error) = {
            let mut status = self.shared.status.lock().unwrap();
            status.listeners.insert(id, listener.clone());
            (status.building, status.ready, status.error.clone())
        };
        listener(
            json!({"jsonrpc":"2.0","method":"window/workDoneProgress/create","id":"typeql-model-progress","params":{"token":"typeql-model"}}),
        );
        if building {
            listener(progress("begin", None));
        } else if ready {
            listener(progress("end", error.as_deref()));
        }
        Subscription {
            shared: Arc::downgrade(&self.shared),
            id,
            remote: None,
        }
    }
    /// A new client input can reveal a saved dependency outside the project
    /// entrypoint. It is still evaluated by the saved builder, never a client.
    pub(crate) fn require_modules(&self, modules: Vec<String>) -> Result<(), String> {
        if let Some(remote) = &self.remote {
            return remote.call("require_modules", json!(modules)).map(|_| ());
        }
        let mut status = self.shared.status.lock().unwrap();
        let before = status.modules.len();
        for module in modules {
            if module == self.workspace.entrypoint
                || module == "typeql"
                || module.starts_with("typeql.")
                || status.available_modules.contains(&module)
            {
                continue;
            }
            if crate::scheduler::module_path(&self.workspace, &module).is_some() {
                status.modules.insert(module);
            }
        }
        if status.modules.len() > 4096 {
            return Err("Saved dependency module limit exceeded (4096)".into());
        }
        if status.modules.len() != before {
            status.ready = false;
            self.shared.events.fetch_add(1, Ordering::Release);
            self.shared.wake.notify_all();
        }
        Ok(())
    }
    fn inputs_current(&self) -> bool {
        let mut inputs = self.shared.inputs.lock().unwrap();
        // Foreground calls can discover inputs after the last build. Check
        // their observed stamps too, without advancing the accepted version.
        merge_observed(&self.host, &mut inputs);
        inputs.iter().all(|(path, stamp)| Stamp::at(path) == *stamp)
    }
    pub fn wait(&self, cancel: impl Fn() -> bool) -> Result<(), String> {
        if let Some(remote) = &self.remote {
            return remote.wait(cancel);
        }
        let mut status = self.shared.status.lock().unwrap();
        let mut counted = false;
        loop {
            if cancel() || self.shared.stop.load(Ordering::Acquire) {
                return Err(crate::worker::REQUEST_CANCELLED.into());
            }
            let stale = status.ready && !self.inputs_current();
            if status.ready && !stale {
                return status.error.clone().map_or(Ok(()), Err);
            }
            if stale {
                status.ready = false;
                self.shared.events.fetch_add(1, Ordering::Release);
                self.shared.wake.notify_all();
            }
            if !counted {
                self.host.record_builder_wait();
                counted = true;
            }
            status = self
                .shared
                .wake
                .wait_timeout(status, Duration::from_millis(20))
                .unwrap()
                .0;
        }
    }
    pub(crate) fn module_failures(
        &self,
    ) -> Result<std::collections::BTreeMap<String, String>, String> {
        if let Some(remote) = &self.remote {
            return serde_json::from_value(remote.call("module_failures", Value::Null)?)
                .map_err(|e| e.to_string());
        }
        Ok(self.shared.status.lock().unwrap().module_failures.clone())
    }
    pub(crate) fn ready_hint(&self) -> bool {
        if let Some(remote) = &self.remote {
            return remote
                .call("model_state", Value::Null)
                .ok()
                .is_some_and(|v| v["ready"] == true);
        }
        // The watcher owns input validation. Readers only inspect the state
        // published by its build wave, without walking saved input files.
        let status = self.shared.status.lock().unwrap();
        status.ready && !status.building
    }

    pub fn did_save(&self, _path: &Path) {
        if let Some(remote) = &self.remote {
            let _ = remote.call("saved", Value::Null);
            return;
        }
        // Acknowledging saved must not leave an old ready flag until the next
        // watcher poll. Keep unchanged saves ready and retain accepted stamps
        // so the build loop still discovers the changed inputs itself.
        let mut status = self.shared.status.lock().unwrap();
        if status.ready && !self.inputs_current() {
            status.ready = false;
        }
        self.shared.events.fetch_add(1, Ordering::Release);
        self.shared.wake.notify_all();
    }
    pub fn shutdown(&self) {
        if self.remote.is_some() {
            return;
        }
        {
            let _status = self.shared.status.lock().unwrap();
            self.shared.stop.store(true, Ordering::Release);
            self.shared.wake.notify_all();
        }
        if let Some(thread) = self.thread.lock().unwrap().take() {
            let _ = thread.join();
        }
        self.host.invalidate_overlays();
    }
    pub fn builds(&self) -> u64 {
        self.shared.status.lock().unwrap().builds
    }
    pub fn is_alive(&self) -> bool {
        self.remote.as_ref().is_none_or(|remote| remote.is_alive())
    }
    pub fn input_version(&self) -> Result<String, String> {
        self.input_version_cancellable(None)
    }
    pub fn input_version_cancellable(&self, cancel: Option<&AtomicBool>) -> Result<String, String> {
        if let Some(remote) = &self.remote {
            return match cancel {
                Some(cancel) => remote.call_cancellable("inputs", Value::Null, cancel),
                None => remote.call("inputs", Value::Null),
            }?
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "Invalid input version".into());
        }
        let mut extra: Vec<_> = self.shared.inputs.lock().unwrap().keys().cloned().collect();
        extra.push(self.workspace.syntax_helper_path());
        extra.extend(
            ["typeql.json", "typeql.local.json", "typeql.lock"]
                .into_iter()
                .map(|name| self.workspace.root.join(name)),
        );
        extra.extend(self.host.observed.lock().unwrap().keys().cloned());
        extra.extend(
            self.host
                .context_inputs
                .lock()
                .unwrap()
                .values()
                .flatten()
                .cloned(),
        );
        let mut previous = self.version_snapshot.lock().unwrap();
        let snapshot = crate::inputs::Snapshot::scan_cancellable(
            &self.workspace.root,
            Some(&self.workspace.library),
            &extra,
            previous.as_ref(),
            &[],
            cancel,
        )
        .map_err(|error| {
            if cancel.is_some_and(|cancel| cancel.load(Ordering::Acquire)) {
                crate::worker::REQUEST_CANCELLED.into()
            } else {
                error
            }
        })?;
        use sha2::{Digest, Sha256};
        let hashes: Vec<_> = snapshot
            .files
            .iter()
            .filter_map(|(path, file)| file.hash.as_ref().map(|hash| (path, hash)))
            .collect();
        let digest = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&hashes).map_err(|e| e.to_string())?)
        );
        if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
            let changed: Vec<_> = snapshot
                .files
                .iter()
                .filter(|(path, file)| {
                    file.hash.as_deref()
                        != previous
                            .as_ref()
                            .and_then(|previous| previous.files.get(*path))
                            .and_then(|file| file.hash.as_deref())
                })
                .map(|(path, _)| path)
                .collect();
            eprintln!("typeql-input-version: digest={digest} changed={changed:?}");
        }
        *previous = Some(snapshot);
        Ok(digest)
    }
}
impl Drop for ModelBuilder {
    fn drop(&mut self) {
        self.shutdown();
    }
}
fn wake(shared: &Shared) {
    let _status = shared.status.lock().unwrap();
    shared.events.fetch_add(1, Ordering::Release);
    shared.wake.notify_all();
}
fn progress(kind: &str, message: Option<&str>) -> Value {
    let mut value = json!({"jsonrpc":"2.0","method":"$/progress","params":{"token":"typeql-model","value":{"kind":kind,"title":"TypeQL: build saved model","cancellable":false}}});
    if let Some(message) = message {
        value["params"]["value"]["message"] = json!(message);
    }
    value
}
fn publish(shared: &Shared, value: Value) {
    let listeners: Vec<_> = shared
        .status
        .lock()
        .unwrap()
        .listeners
        .values()
        .cloned()
        .collect();
    for listener in listeners {
        listener(value.clone());
    }
}
fn merge_observed(host: &Host, files: &mut BTreeMap<PathBuf, Option<Stamp>>) {
    for (path, stamp) in host.observed.lock().unwrap().iter() {
        files.entry(path.clone()).or_insert_with(|| stamp.clone());
    }
}
fn changed(files: &mut BTreeMap<PathBuf, Option<Stamp>>) -> bool {
    let mut changed = false;
    for (path, stamp) in files {
        let current = Stamp::at(path);
        if *stamp != current {
            *stamp = current;
            changed = true;
        }
    }
    changed
}
/// Watch parent directories so atomic-save renames retain coverage. Only model
/// input directories are registered; target/ and node_modules are never walked.
struct InputWatch {
    watcher: Option<notify::RecommendedWatcher>,
    directories: std::collections::HashSet<PathBuf>,
}
impl InputWatch {
    fn new(shared: Arc<Shared>, workspace: &Workspace) -> Self {
        use notify::Watcher;
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            let relevant = event.as_ref().map_or(true, |event| {
                if matches!(event.kind, notify::EventKind::Access(_)) {
                    return false;
                }
                event.paths.iter().any(|p| {
                    if p.components().any(|part| {
                        matches!(
                            part.as_os_str().to_str(),
                            Some(
                                "target"
                                    | "node_modules"
                                    | ".git"
                                    | ".jj"
                                    | ".typeql"
                                    | ".angular"
                                    | "dist"
                            )
                        )
                    }) {
                        return false;
                    }
                    p.extension().is_some_and(|e| e == "lua" || e == "json")
                        || p.is_dir()
                        || p.file_name().is_some_and(|name| {
                            name == "typeql.lock"
                                || name == "typeql"
                                || name == "typeql-lsp"
                                || name == "typeql.exe"
                                || name == "typeql-lsp.exe"
                        })
                })
            });
            if relevant {
                wake(&shared);
            }
        })
        .ok();
        let mut result = Self {
            watcher,
            directories: Default::default(),
        };
        if let Some(watcher) = &mut result.watcher {
            for path in [&workspace.root, &workspace.library.join("lua")] {
                if path.is_dir()
                    && watcher
                        .watch(path, notify::RecursiveMode::Recursive)
                        .is_ok()
                {
                    result.directories.insert(path.to_owned());
                }
            }
        }
        result
    }
    fn sync(&mut self, files: &BTreeMap<PathBuf, Option<Stamp>>) {
        use notify::Watcher;
        let Some(watcher) = self.watcher.as_mut() else {
            return;
        };
        for path in files.keys() {
            let mut parent = path.parent();
            while parent.is_some_and(|p| !p.is_dir()) {
                parent = parent.and_then(Path::parent);
            }
            if let Some(parent) = parent {
                if !self.directories.iter().any(|root| parent.starts_with(root))
                    && watcher
                        .watch(parent, notify::RecursiveMode::NonRecursive)
                        .is_ok()
                {
                    self.directories.insert(parent.to_owned());
                }
            }
        }
    }
    fn fallback(&self) -> Duration {
        if self.watcher.is_some() {
            Duration::from_secs(30)
        } else {
            Duration::from_millis(250)
        }
    }
}
fn manage(workspace: Workspace, host: Host, shared: Arc<Shared>, model_inputs: Option<Value>) {
    let mut files = BTreeMap::new();
    let module = workspace.entrypoint.replace('.', "/");
    for path in [
        workspace.root.join(format!("{module}.lua")),
        workspace.root.join(format!("lua/{module}.lua")),
        workspace.root.join(format!("{module}/init.lua")),
        workspace.root.join(format!("lua/{module}/init.lua")),
        workspace.root.join("typeql.json"),
        workspace.root.join("typeql.local.json"),
        workspace.root.join("typeql.lock"),
        workspace.syntax_helper_path(),
        workspace.library.join("sdk.json"),
    ] {
        files.insert(path.clone(), Stamp::at(&path));
    }
    let input_watch = Arc::new(Mutex::new(InputWatch::new(shared.clone(), &workspace)));
    let mut needs_build = true;
    let mut input_tree = String::new();
    while !shared.stop.load(Ordering::Acquire) {
        let events = shared.events.load(Ordering::Acquire);
        merge_observed(&host, &mut files);
        input_watch.lock().unwrap().sync(&files);
        let current_tree = crate::inputs::Snapshot::scan(
            &workspace.root,
            Some(&workspace.library),
            &[],
            None,
            &[],
        )
        .map(|snapshot| snapshot.layout_hash)
        .unwrap_or_default();
        let modules = {
            let status = shared.status.lock().unwrap();
            needs_build |= status.modules != status.completed_modules;
            status.modules.clone()
        };
        needs_build |= changed(&mut files) || current_tree != input_tree;
        input_tree = current_tree;
        if !needs_build {
            let delay = input_watch.lock().unwrap().fallback();
            let status = shared.status.lock().unwrap();
            if shared.stop.load(Ordering::Acquire)
                || shared.events.load(Ordering::Acquire) != events
            {
                continue;
            }
            let _ = shared.wake.wait_timeout(status, delay).unwrap();
            continue;
        }
        needs_build = false;
        let listeners = {
            let mut status = shared.status.lock().unwrap();
            status.ready = false;
            status.error = None;
            status.building = true;
            status.listeners.values().cloned().collect::<Vec<_>>()
        };
        for listener in listeners {
            listener(progress("begin", None));
        }
        // A dedicated cancellation source observes disk inputs and shutdown only.
        let cancel = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        *host.observed.lock().unwrap() = files.clone();
        let watcher_host = host.clone();
        let watcher_shared = shared.clone();
        let cancelled = cancel.clone();
        let units = crate::scheduler::Units::default();
        let watching_units = units.clone();
        let done = finished.clone();
        let mut watched = files.clone();
        if let Ok(inventory) = crate::inputs::stamps(&workspace.root, None, &[]) {
            watched.extend(inventory);
        }
        let started_inputs = watched.clone();
        let registrations = input_watch.clone();
        let watcher = std::thread::spawn(move || {
            while !done.load(Ordering::Acquire) {
                let events = watcher_shared.events.load(Ordering::Acquire);
                merge_observed(&watcher_host, &mut watched);
                registrations.lock().unwrap().sync(&watched);
                if watcher_shared.stop.load(Ordering::Acquire) {
                    cancelled.store(true, Ordering::Release);
                    break;
                }
                for (path, stamp) in &mut watched {
                    let current = Stamp::at(path);
                    if *stamp != current {
                        *stamp = current;
                        watching_units.changed(path);
                    }
                }
                if cancelled.load(Ordering::Acquire) {
                    break;
                }
                let delay = registrations.lock().unwrap().fallback();
                let status = watcher_shared.status.lock().unwrap();
                if watcher_shared.stop.load(Ordering::Acquire) {
                    cancelled.store(true, Ordering::Release);
                    break;
                }
                if done.load(Ordering::Acquire) {
                    break;
                }
                if watcher_shared.events.load(Ordering::Acquire) != events {
                    continue;
                }
                let _ = watcher_shared.wake.wait_timeout(status, delay).unwrap();
            }
        });
        let mut worker = Worker::builder(host.clone());
        worker.saved_modules = modules.clone();
        worker.track_units(units);
        let reporting = shared.clone();
        worker.progress(Arc::new(move |n, m| {
            let mut value = progress("report", Some(&format!("Пересчёт: {n} из {m}")));
            if m > 0 {
                value["params"]["value"]["percentage"] = json!(n * 100 / m);
            }
            publish(&reporting, value);
        }));
        worker.set_environment(model_inputs.clone());
        worker.set_cancellation(cancel.clone());
        let result = (|| {
            let current = Workspace::load(&workspace.root)?;
            current.verify()?;
            for path in [
                current.syntax_helper_path(),
                current.library.join("sdk.json"),
            ] {
                host.observed
                    .lock()
                    .unwrap()
                    .entry(path.clone())
                    .or_insert_with(|| Stamp::at(&path));
            }
            let refreshed = host.refresh(current.clone());
            loop {
                if cancel.load(Ordering::Acquire) {
                    return Err(crate::worker::REQUEST_CANCELLED.into());
                }
                match refreshed.recv_timeout(Duration::from_millis(5)) {
                    Ok(result) => {
                        result?;
                        break;
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(error) => return Err(error.to_string()),
                }
            }
            worker.build_model(&current, false)
        })();
        drop(worker);
        {
            let _status = shared.status.lock().unwrap();
            finished.store(true, Ordering::Release);
            shared.wake.notify_all();
        }
        let _ = watcher.join();
        if shared.stop.load(Ordering::Acquire) {
            shared.status.lock().unwrap().building = false;
            publish(&shared, progress("end", Some("Cancelled")));
            shared.wake.notify_all();
            break;
        }
        merge_observed(&host, &mut files);
        let mut before = started_inputs;
        merge_observed(&host, &mut before);
        let disk_changed = changed(&mut before) || changed(&mut files);
        let retry = result
            .as_ref()
            .is_ok_and(|response| matches!(response["code"].as_str(), Some("input-conflict")));
        let interrupted = cancel.load(Ordering::Acquire) || disk_changed || retry;
        if interrupted && !shared.stop.load(Ordering::Acquire) {
            publish(&shared, progress("end", Some("Inputs changed; restarting")));
            needs_build = true;
            continue;
        }
        let failure = match &result {
            Err(error) => Some(error.clone()),
            Ok(response) if response["ok"] != true => Some(
                response["error"]
                    .as_str()
                    .unwrap_or("model build failed")
                    .to_owned(),
            ),
            _ => None,
        };
        if let Ok(response) = &result {
            for path in response["model_inputs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                let path = PathBuf::from(path);
                let stamp = before
                    .get(&path)
                    .cloned()
                    .unwrap_or_else(|| Stamp::at(&path));
                files.insert(path, stamp);
            }
        }
        *shared.inputs.lock().unwrap() = files.clone();
        let listeners = {
            let mut status = shared.status.lock().unwrap();
            status.building = false;
            status.completed_modules = modules.clone();
            status.ready = status.modules == modules;
            status.error = failure.clone();
            status.module_failures = result
                .as_ref()
                .ok()
                .and_then(|response| {
                    serde_json::from_value(response["module_failures"].clone()).ok()
                })
                .unwrap_or_default();
            if failure.is_none() {
                if let Ok(response) = &result {
                    status.available_modules = response["saved_modules"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect();
                }
                status.builds += 1;
            }
            status.listeners.values().cloned().collect::<Vec<_>>()
        };
        host.invalidate_overlays();
        shared.wake.notify_all();
        for listener in listeners {
            listener(progress("end", failure.as_deref()));
        }
        let source = [
            workspace.root.join(format!("lua/{module}.lua")),
            workspace.root.join(format!("lua/{module}/init.lua")),
            workspace.root.join(format!("{module}.lua")),
            workspace.root.join(format!("{module}/init.lua")),
        ]
        .into_iter()
        .find(|p| p.is_file())
        .unwrap_or_else(|| workspace.root.join(format!("{module}.lua")));
        let uri = crate::platform::file_uri(&source);
        if let Some(failure) = failure {
            eprintln!("typeql: saved model build failed: {failure}");
            publish(
                &shared,
                json!({"jsonrpc":"2.0","method":"window/logMessage","params":{"type":1,"message":format!("TypeQL model build failed: {failure}")}}),
            );
            publish(
                &shared,
                json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":uri,"diagnostics":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"severity":1,"source":"TypeQL","message":failure}]}}),
            );
        } else {
            publish(
                &shared,
                json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":uri,"diagnostics":[]}}),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // No watcher/manager thread: the response must validate inputs itself.
    fn ready_without_watcher() -> ModelBuilder {
        let root =
            std::env::temp_dir().join(format!("typeql-ready-stamps-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let workspace = Workspace {
            root,
            library: Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .to_owned(),
            entrypoint: "project".into(),
        };
        ModelBuilder {
            host: Host::start(workspace.clone()).unwrap(),
            workspace,
            shared: Arc::new(Shared {
                status: Mutex::new(Status {
                    ready: true,
                    ..Status::default()
                }),
                inputs: Default::default(),
                wake: Default::default(),
                stop: AtomicBool::new(false),
                events: Default::default(),
            }),
            thread: Mutex::new(None),
            remote: None,
            model_inputs: None,
            version_snapshot: Default::default(),
        }
    }

    #[test]
    fn published_module_table_hover_does_not_wait_for_an_unrelated_builder() {
        let root =
            std::env::temp_dir().join(format!("typeql-module-hover-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let workspace = Workspace {
            root: root.clone(),
            library: Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .to_owned(),
            entrypoint: "project".into(),
        };
        std::fs::write(
            root.join("typeql.json"),
            serde_json::to_vec(&json!({"entrypoint":"project","library":workspace.library}))
                .unwrap(),
        )
        .unwrap();
        std::fs::write(
            root.join("project.lua"),
            "return function() return {project=require('typeql').project(),schema=require('schema')} end\n",
        )
        .unwrap();
        std::fs::write(
            root.join("schema.lua"),
            "local p=require('typeql').project()\nreturn {Model=p:dimension('Thing')}\n",
        )
        .unwrap();
        let path = root.join("draft.lua");
        let source = "local schema=require('schema')\nlocal value=schema.Model\n";
        std::fs::write(&path, source).unwrap();
        let model = ModelBuilder::owned(workspace).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        model
            .wait(|| std::time::Instant::now() >= deadline)
            .unwrap();
        let uri = crate::platform::file_uri(&path);
        let documents = HashMap::from([(
            uri.clone(),
            crate::requests::Document {
                text: source.into(),
                version: Some(1),
                probe_offsets: crate::syntax::probe_offsets(source).unwrap(),
            },
        )]);
        let mut writer = Worker::default();
        writer.attach(model.clone());
        writer.context_pool(77);
        assert_eq!(
            crate::requests::evaluate_diagnostic(
                &mut writer,
                &root,
                &documents,
                &json!({"textDocument":{"uri":uri}})
            )
            .unwrap(),
            json!([])
        );
        {
            let mut status = model.shared.status.lock().unwrap();
            status.ready = false;
            status.building = true;
        }
        let mut reader = Worker::default();
        reader.attach(model.clone());
        reader.context_pool(77);
        reader.snapshot_reads();
        reader.prepare(&root, None);
        assert!(!model.ready_hint());
        let hover = crate::requests::evaluate_request(
            &mut reader,
            &root,
            &documents,
            "hover",
            &json!({"textDocument":{"uri":uri},"position":{"line":0,"character":6}}),
            None,
        )
        .unwrap();
        assert_eq!(
            hover,
            Value::Null,
            "a published module table has no declaration hover even while the collector builds"
        );
        let declaration = crate::requests::evaluate_request(
            &mut reader,
            &root,
            &documents,
            "hover",
            &json!({"textDocument":{"uri":uri},"position":{"line":1,"character":6}}),
            None,
        )
        .unwrap();
        assert_eq!(
            declaration["data"]["freshness"]["state"], "preparing",
            "a declaration still waits for the saved writer: {declaration}"
        );
        assert!(
            !model.ready_hint(),
            "the collector stayed busy throughout the snapshot read"
        );
        drop((reader, writer, model));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn wait_checks_newly_observed_inputs_before_returning_ready() {
        let model = ready_without_watcher();
        let root = model.workspace.root.clone();
        let input = root.join("late-input");
        std::fs::write(&input, "before").unwrap();
        let accepted = Stamp::at(&input);
        model
            .host
            .observed
            .lock()
            .unwrap()
            .insert(input.clone(), accepted.clone());
        std::fs::write(&input, "changed since observation").unwrap();
        let attempts = std::sync::atomic::AtomicUsize::new(0);
        let result = model.wait(|| attempts.fetch_add(1, Ordering::Relaxed) > 0);
        assert_eq!(result.unwrap_err(), crate::worker::REQUEST_CANCELLED);
        assert!(!model.ready_hint());
        assert_eq!(
            model.shared.inputs.lock().unwrap().get(&input),
            Some(&accepted)
        );
        drop(model);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn saved_checks_stamps_synchronously_and_preserves_the_accepted_version() {
        let model = ready_without_watcher();
        let root = model.workspace.root.clone();
        let input = root.join("input");
        // A previously absent path becoming a file is an input change too.
        model
            .host
            .observed
            .lock()
            .unwrap()
            .insert(input.clone(), None);
        model.did_save(&input);
        assert!(model.ready_hint(), "unchanged saves must remain ready");
        std::fs::write(&input, "created before the watcher can poll").unwrap();
        model.did_save(&input);
        assert!(!model.ready_hint(), "saved acknowledged an old ready state");
        assert_eq!(model.shared.inputs.lock().unwrap().get(&input), Some(&None));
        drop(model);
        std::fs::remove_dir_all(root).unwrap();
    }
}
