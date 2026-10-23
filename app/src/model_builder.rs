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
    generation: u64,
    listeners: Vec<Listener>,
}
struct Shared {
    status: Mutex<Status>,
    inputs: Mutex<BTreeMap<PathBuf, Option<Stamp>>>,
    wake: Condvar,
    stop: AtomicBool,
}
pub struct ModelBuilder {
    pub host: Host,
    workspace: Workspace,
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}
static PROJECTS: OnceLock<Mutex<HashMap<PathBuf, Weak<ModelBuilder>>>> = OnceLock::new();
impl ModelBuilder {
    pub fn shared(workspace: Workspace) -> Result<Arc<Self>, String> {
        let mut projects = PROJECTS.get_or_init(Default::default).lock().unwrap();
        projects.retain(|_, model| model.strong_count() > 0);
        if let Some(model) = projects.get(&workspace.root).and_then(Weak::upgrade) {
            return Ok(model);
        }
        workspace.verify()?;
        let host = Host::start(workspace.clone())?;
        let shared = Arc::new(Shared {
            status: Mutex::new(Status::default()),
            inputs: Mutex::new(BTreeMap::new()),
            wake: Condvar::new(),
            stop: AtomicBool::new(false),
        });
        let run = shared.clone();
        let worker_host = host.clone();
        let project = workspace.clone();
        let thread = std::thread::Builder::new()
            .name("typeql-model-builder".into())
            .spawn(move || manage(project, worker_host, run))
            .map_err(|e| e.to_string())?;
        let model = Arc::new(Self {
            host,
            workspace,
            shared,
            thread: Mutex::new(Some(thread)),
        });
        projects.insert(model.workspace.root.clone(), Arc::downgrade(&model));
        Ok(model)
    }
    pub fn subscribe(&self, listener: Listener) {
        let mut status = self.shared.status.lock().unwrap();
        listener(
            json!({"jsonrpc":"2.0","method":"window/workDoneProgress/create","id":"typeql-model-progress","params":{"token":"typeql-model"}}),
        );
        if status.building {
            listener(progress("begin", None));
        }
        status.listeners.push(listener);
    }
    pub fn wait(&self, cancel: impl Fn() -> bool) -> Result<(), String> {
        let mut status = self.shared.status.lock().unwrap();
        loop {
            if cancel() || self.shared.stop.load(Ordering::Acquire) {
                return Err(crate::worker::REQUEST_CANCELLED.into());
            }
            let stale = status.ready
                && self
                    .shared
                    .inputs
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|(path, stamp)| Stamp::at(path) != *stamp);
            if status.ready
                && !stale
                && status.generation == self.host.rebuild.load(Ordering::Acquire)
            {
                return status.error.clone().map_or(Ok(()), Err);
            }
            if stale {
                self.shared.wake.notify_all();
            }
            status = self
                .shared
                .wake
                .wait_timeout(status, Duration::from_millis(5))
                .unwrap()
                .0;
        }
    }
    pub fn did_save(&self, _path: &Path) {
        // The watcher compares content versions. A didSave for the version it
        // already saw must not restart the same build a second time.
        self.shared.wake.notify_all();
    }
    pub fn shutdown(&self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.wake.notify_all();
        if let Some(thread) = self.thread.lock().unwrap().take() {
            let _ = thread.join();
        }
        self.host.invalidate_overlays();
    }
    pub fn builds(&self) -> u64 {
        self.shared.status.lock().unwrap().builds
    }
}
impl Drop for ModelBuilder {
    fn drop(&mut self) {
        self.shutdown();
    }
}
fn progress(kind: &str, message: Option<&str>) -> Value {
    let mut value = json!({"jsonrpc":"2.0","method":"$/progress","params":{"token":"typeql-model","value":{"kind":kind,"title":"TypeQL: build saved model","cancellable":false}}});
    if let Some(message) = message {
        value["params"]["value"]["message"] = json!(message);
    }
    value
}
fn publish(shared: &Shared, value: Value) {
    let listeners = shared.status.lock().unwrap().listeners.clone();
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
fn manage(workspace: Workspace, host: Host, shared: Arc<Shared>) {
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
    let mut generation = host.rebuild.load(Ordering::Acquire);
    let mut needs_build = true;
    while !shared.stop.load(Ordering::Acquire) {
        merge_observed(&host, &mut files);
        let observed = host.rebuild.load(Ordering::Acquire);
        needs_build |= changed(&mut files) || observed != generation;
        generation = observed;
        if !needs_build {
            let status = shared.status.lock().unwrap();
            let _ = shared
                .wake
                .wait_timeout(status, Duration::from_millis(50))
                .unwrap();
            continue;
        }
        needs_build = false;
        let listeners = {
            let mut status = shared.status.lock().unwrap();
            status.ready = false;
            status.error = None;
            status.building = true;
            status.listeners.clone()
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
        let done = finished.clone();
        let mut watched = files.clone();
        let watcher = std::thread::spawn(move || {
            while !done.load(Ordering::Acquire) {
                merge_observed(&watcher_host, &mut watched);
                if watcher_shared.stop.load(Ordering::Acquire) || changed(&mut watched) {
                    cancelled.store(true, Ordering::Release);
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let mut worker = Worker::builder(host.clone());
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
            worker.build_model(&current, generation > 0)
        })();
        drop(worker);
        finished.store(true, Ordering::Release);
        let _ = watcher.join();
        if shared.stop.load(Ordering::Acquire) {
            shared.status.lock().unwrap().building = false;
            publish(&shared, progress("end", Some("Cancelled")));
            shared.wake.notify_all();
            break;
        }
        merge_observed(&host, &mut files);
        let disk_changed = changed(&mut files);
        let retry = result.as_ref().is_ok_and(|response| {
            matches!(
                response["code"].as_str(),
                Some("restart" | "input-conflict")
            )
        });
        let interrupted = cancel.load(Ordering::Acquire) || disk_changed || retry;
        if interrupted && !shared.stop.load(Ordering::Acquire) {
            publish(&shared, progress("end", Some("Inputs changed; restarting")));
            needs_build = true;
            generation = host.rebuild.load(Ordering::Acquire);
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
        generation = host.rebuild.load(Ordering::Acquire);
        if let Ok(response) = &result {
            for path in response["model_inputs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                let path = PathBuf::from(path);
                files.insert(path.clone(), Stamp::at(&path));
            }
        }
        *shared.inputs.lock().unwrap() = files.clone();
        let listeners = {
            let mut status = shared.status.lock().unwrap();
            status.building = false;
            status.ready = true;
            status.error = failure.clone();
            status.generation = generation;
            if failure.is_none() {
                status.builds += 1;
            }
            status.listeners.clone()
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
