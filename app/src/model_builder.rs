//! The workspace owns one saved model. Notifications record hashes; requests build.
use crate::{engine_host::Host, worker::Worker, workspace::Workspace};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex, OnceLock, Weak,
    },
    thread::JoinHandle,
};
type Listener = Arc<dyn Fn(Value) + Send + Sync>;
#[derive(Default)]
struct Status {
    generation: u64,
    demanded: u64,
    completed: u64,
    running: Option<(u64, u64)>,
    active_pending: BTreeMap<String, Option<String>>,
    completed_generation: u64,
    error: Option<String>,
    builds: u64,
    module_failures: BTreeMap<String, String>,
    report: Value,
    listeners: HashMap<u64, Listener>,
    operations: VecDeque<SavedOperation>,
    active_operation: Option<Arc<AtomicBool>>,
}
type Answer = Arc<Mutex<Option<Result<Value, String>>>>;
/// Queries are answered on the builder thread after the rebuild they waited
/// for (architecture §6.4): one queue per workspace, one Lua executor.
struct SavedOperation {
    operation: String,
    request: Value,
    explorer: Option<crate::protocol::Explorer>,
    cancel: Arc<AtomicBool>,
    answer: Answer,
}
struct Shared {
    status: Mutex<Status>,
    wake: Condvar,
    stop: Arc<AtomicBool>,
}
pub struct ModelBuilder {
    pub host: Host,
    workspace: Workspace,
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
    watcher: Mutex<Option<notify::RecommendedWatcher>>,
    remote: Option<crate::workspace_owner::Client>,
    model_inputs: Option<Value>,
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
        if let Some(model) = projects
            .get(&workspace.root)
            .and_then(Weak::upgrade)
            .filter(|m| m.is_alive())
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
                    wake: Condvar::new(),
                    stop: Arc::new(AtomicBool::new(false)),
                }),
                thread: Mutex::new(None),
                watcher: Mutex::new(None),
                remote: Some(remote),
                model_inputs: None,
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
        use notify::Watcher;
        workspace.verify()?;
        let host = Host::start_owned_with_inputs(workspace.clone(), model_inputs.clone())?;
        let shared = Arc::new(Shared {
            status: Mutex::new(Status {
                generation: 1,
                ..Default::default()
            }),
            wake: Condvar::new(),
            stop: Arc::new(AtomicBool::new(false)),
        });
        // Startup only compares saved bytes. The semantic scanner runs at a request barrier.
        let files = host.saved_files().ok_or("Missing saved file controller")?;
        let mut paths = files.paths().map_err(|e| e.to_string())?;
        if let Some(path) = crate::scheduler::module_path(&workspace, &workspace.entrypoint) {
            paths.push(path.to_string_lossy().into_owned());
        }
        files
            .record_all(paths.iter().map(|path| (Path::new(path), None)))
            .map_err(|e| e.to_string())?;
        let watch_shared = shared.clone();
        let watch_files = files.clone();
        let root = workspace.root.clone();
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                let Ok(event) = event else { return };
                if matches!(event.kind, notify::EventKind::Access(_)) {
                    return;
                }
                for path in event.paths {
                    if path.strip_prefix(&root).map_or(true, ignored) {
                        continue;
                    }
                    if model_file(&path) || watch_files.is_tracked(&path).unwrap_or(false) {
                        let mut status = watch_shared.status.lock().unwrap();
                        if let Err(error) = watch_files.record(
                            &path,
                            status.active_pending.get(path.to_string_lossy().as_ref()),
                        ) {
                            eprintln!("typeql: cannot record saved file: {error}");
                            continue;
                        }
                        status.generation += 1;
                        watch_shared.wake.notify_all();
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        watcher
            .watch(&workspace.root, notify::RecursiveMode::Recursive)
            .map_err(|e| e.to_string())?;
        let project = workspace.clone();
        let worker_host = host.clone();
        let run = shared.clone();
        let inputs = model_inputs.clone();
        let thread = std::thread::Builder::new()
            .name("typeql-model-builder".into())
            .spawn(move || manage(project, worker_host, run, inputs))
            .map_err(|e| e.to_string())?;
        Ok(Arc::new(Self {
            host,
            workspace,
            shared,
            thread: Mutex::new(Some(thread)),
            watcher: Mutex::new(Some(watcher)),
            remote: None,
            model_inputs,
        }))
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
                            listener(message)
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
        self.shared
            .status
            .lock()
            .unwrap()
            .listeners
            .insert(id, listener);
        Subscription {
            shared: Arc::downgrade(&self.shared),
            id,
            remote: None,
        }
    }
    pub fn wait(&self, cancel: impl Fn() -> bool) -> Result<(), String> {
        if let Some(remote) = &self.remote {
            return remote.wait(cancel);
        }
        let mut status = self.shared.status.lock().unwrap();
        let target = status.generation;
        let ticket = match status.running {
            Some((attempt, generation)) if generation >= target => attempt,
            _ => status.completed + 1 + u64::from(status.running.is_some()),
        };
        status.demanded = status.demanded.max(ticket);
        self.shared.wake.notify_all();
        loop {
            if cancel() || self.shared.stop.load(Ordering::Acquire) {
                return Err(crate::worker::REQUEST_CANCELLED.into());
            }
            if status.completed >= ticket {
                return status.error.clone().map_or(Ok(()), Err);
            }
            status = self.shared.wake.wait(status).unwrap();
        }
    }
    pub(crate) fn execute_saved(
        &self,
        operation: &str,
        request: Value,
        explorer: Option<&crate::protocol::Explorer>,
        cancel: impl Fn() -> bool,
    ) -> Result<Value, String> {
        if let Some(remote) = &self.remote {
            return remote.call_until(
                "execute_saved",
                json!({"operation":operation,"request":request,"explorer":explorer}),
                cancel,
            );
        }
        if !(operation == "cli" && request["close"] == true) {
            if operation == "diagnostic" {
                if let Some(uri) = request["uri"].as_str() {
                    self.did_save(&crate::platform::uri_path(uri)?);
                }
            }
            self.wait(|| cancel())?;
        }
        let answer = Answer::default();
        let flag = Arc::new(AtomicBool::new(false));
        let mut status = self.shared.status.lock().unwrap();
        status.operations.push_back(SavedOperation {
            operation: operation.into(),
            request,
            explorer: explorer.cloned(),
            cancel: flag.clone(),
            answer: answer.clone(),
        });
        self.shared.wake.notify_all();
        loop {
            if let Some(value) = answer.lock().unwrap().take() {
                return value;
            }
            if cancel() || self.shared.stop.load(Ordering::Acquire) {
                flag.store(true, Ordering::Release);
                return Err(crate::worker::REQUEST_CANCELLED.into());
            }
            status = self.shared.wake.wait(status).unwrap();
        }
    }
    /// Wake local waiters so they re-check their cancellation predicate. Every
    /// source of cancellation calls this after setting its flag.
    pub fn interrupt(&self) {
        let _status = self.shared.status.lock().unwrap();
        self.shared.wake.notify_all();
    }
    pub fn rebuild(&self, cancel: impl Fn() -> bool) -> Result<Value, String> {
        if let Some(remote) = &self.remote {
            return remote.call_until("rebuild", Value::Null, cancel);
        }
        self.wait(cancel)?;
        let mut report = self.report()?;
        report["errors"] = self.host.read_model(json!({"kind":"diagnostics"}))?;
        Ok(report)
    }
    /// `typeql/inspect`: names of one namespace after the rebuild this request
    /// waits for (architecture §6.4); a black-box view for acceptance tests.
    pub fn inspect(&self, params: &Value, cancel: impl Fn() -> bool) -> Result<Value, String> {
        self.wait(cancel)?;
        self.host.read_model(
            json!({"kind":"inspect","namespace":params["namespace"],"name":params["name"],"cell":params["cell"]}),
        )
    }
    pub fn report(&self) -> Result<Value, String> {
        if let Some(remote) = &self.remote {
            return remote.call("report", Value::Null);
        }
        let status = self.shared.status.lock().unwrap();
        let files = self.host.saved_files().unwrap();
        Ok(
            json!({"revision":files.revision().map_err(|e|e.to_string())?,"pending":files.pending().map_err(|e|e.to_string())?,"building":status.running.is_some(),"builds":status.builds,"attempt":status.report,"parse_work":typeql_protocol::lua::parse_work(),"cells":self.host.read_model(json!({"kind":"inspect_cells"}))?,"names":self.host.read_model(json!({"kind":"inspect_names"}))?}),
        )
    }
    pub(crate) fn module_failures(&self) -> Result<BTreeMap<String, String>, String> {
        if let Some(remote) = &self.remote {
            return serde_json::from_value(remote.call("module_failures", Value::Null)?)
                .map_err(|e| e.to_string());
        }
        Ok(self.shared.status.lock().unwrap().module_failures.clone())
    }
    pub fn did_save(&self, path: &Path) {
        self.record_saved(vec![path.to_path_buf()]);
    }
    /// File operations and watcher notifications: record the reported paths,
    /// every known path (deletions) and module files discovered under the
    /// project root, in one transaction. Nothing is parsed or executed.
    pub fn did_change_files(&self, paths: Vec<PathBuf>) {
        if let Some(remote) = &self.remote {
            if let Err(error) = remote.call("saved", json!({"paths":paths,"discover":true})) {
                eprintln!("typeql: cannot record changed files: {error}");
            }
            return;
        }
        let mut paths: BTreeSet<_> = paths.into_iter().collect();
        if let Some(files) = self.host.saved_files() {
            match files.paths() {
                Ok(known) => paths.extend(known.into_iter().map(PathBuf::from)),
                Err(error) => eprintln!("typeql: cannot list saved files: {error}"),
            }
        }
        discover(&self.workspace.root, &self.workspace.root, &mut paths);
        self.record_saved(paths.into_iter().collect());
    }
    pub(crate) fn record_saved(&self, paths: Vec<PathBuf>) {
        if let Some(remote) = &self.remote {
            if let Err(error) = remote.call("saved", json!({ "paths": paths })) {
                eprintln!("typeql: cannot record save: {error}");
            }
            return;
        }
        let mut status = self.shared.status.lock().unwrap();
        let Some(files) = self.host.saved_files() else {
            eprintln!("typeql: cannot record save: missing saved file controller");
            return;
        };
        let active = &status.active_pending;
        let result = files.record_all(
            paths
                .iter()
                .map(|path| (path.as_path(), active.get(path.to_string_lossy().as_ref()))),
        );
        if let Err(error) = result {
            eprintln!("typeql: cannot record save: {error}");
            return;
        }
        status.generation += 1;
        self.shared.wake.notify_all();
    }
    pub fn shutdown(&self) {
        if self.remote.is_some() {
            return;
        }
        self.watcher.lock().unwrap().take();
        self.shared.stop.store(true, Ordering::Release);
        if let Some(cancel) = &self.shared.status.lock().unwrap().active_operation {
            cancel.store(true, Ordering::Release);
        }
        self.shared.wake.notify_all();
        if let Some(thread) = self.thread.lock().unwrap().take() {
            let _ = thread.join();
        }
    }
    pub fn builds(&self) -> u64 {
        self.shared.status.lock().unwrap().builds
    }
    pub fn is_alive(&self) -> bool {
        self.remote.as_ref().is_none_or(|r| r.is_alive())
    }
    pub fn input_version(&self) -> Result<String, String> {
        if let Some(remote) = &self.remote {
            return remote
                .call("inputs", Value::Null)?
                .as_str()
                .map(str::to_owned)
                .ok_or("Invalid saved inputs".into());
        }
        let files = self.host.saved_files().unwrap();
        Ok(json!([
            files.revision().map_err(|e| e.to_string())?,
            files.pending().map_err(|e| e.to_string())?
        ])
        .to_string())
    }
}
impl Drop for ModelBuilder {
    fn drop(&mut self) {
        self.shutdown();
    }
}
/// Directories that never contain model sources.
fn ignored(path: &Path) -> bool {
    path.components().any(|c| {
        matches!(
            c.as_os_str().to_str(),
            Some(".typeql" | ".git" | ".jj" | "target" | "node_modules" | ".angular")
        )
    })
}
fn model_file(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "lua")
        || path.file_name().is_some_and(|n| {
            matches!(
                n.to_str(),
                Some("typeql.json" | "typeql.local.json" | "typeql.lock")
            )
        })
}
fn discover(root: &Path, directory: &Path, out: &mut BTreeSet<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if ignored(path.strip_prefix(root).unwrap_or(&path)) {
            continue;
        }
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => discover(root, &path, out),
            Ok(kind) if kind.is_file() && model_file(&path) => {
                out.insert(path);
            }
            _ => {}
        }
    }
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
fn manage(workspace: Workspace, host: Host, shared: Arc<Shared>, inputs: Option<Value>) {
    let mut worker = Worker::builder(host.clone());
    worker.set_environment(inputs);
    worker.set_cancellation(shared.stop.clone());
    loop {
        let (attempt, generation) = {
            let mut status = shared.status.lock().unwrap();
            while status.demanded <= status.completed
                && status.operations.is_empty()
                && !shared.stop.load(Ordering::Acquire)
            {
                status = shared.wake.wait(status).unwrap();
            }
            if shared.stop.load(Ordering::Acquire) {
                break;
            }
            if status.demanded <= status.completed {
                let task = status.operations.pop_front().unwrap();
                status.active_operation = Some(task.cancel.clone());
                drop(status);
                if !task.cancel.load(Ordering::Acquire) {
                    worker.set_cancellation(task.cancel.clone());
                    let result = worker.query_saved(
                        &workspace,
                        &task.operation,
                        task.request,
                        task.explorer.as_ref(),
                    );
                    *task.answer.lock().unwrap() = Some(result);
                }
                worker.set_cancellation(shared.stop.clone());
                let mut status = shared.status.lock().unwrap();
                status.active_operation = None;
                shared.wake.notify_all();
                continue;
            }
            let attempt = status.completed + 1;
            let generation = status.generation;
            status.running = Some((attempt, generation));
            (attempt, generation)
        };
        let files = host.saved_files().unwrap();
        let pending = files.pending().map_err(|e| e.to_string());
        if let Ok(pending) = &pending {
            shared.status.lock().unwrap().active_pending = pending.clone();
        }
        let parsed = typeql_protocol::lua::parse_work();
        let mut did_build = false;
        let mut attempted_storage = json!({});
        let result = (|| {
            let pending = pending?;
            let revision = files.revision().map_err(|e| e.to_string())?;
            let known: BTreeSet<_> = files
                .paths()
                .map_err(|e| e.to_string())?
                .into_iter()
                .collect();
            let observed = crate::scheduler::module_path(&workspace, &workspace.entrypoint)
                .is_some_and(|path| known.contains(path.to_string_lossy().as_ref()));
            if pending.is_empty() && revision > 0 && observed {
                return Ok(
                    json!({"status":"noop","revision":revision,"modules":[],"modules_executed":0,"new_cells":0,"writes":0,"write_tables":{},"deleted_cells":0,"memo_hits":0,"barriers":0,"parsed":0}),
                );
            }
            did_build = true;
            publish(
                &shared,
                json!({"jsonrpc":"2.0","method":"$/progress","params":{"token":"typeql-model","value":{"kind":"begin","title":"TypeQL: build saved model","cancellable":false}}}),
            );
            let current = Workspace::load(&workspace.root)?;
            current.verify()?;
            host.rebuild_begin()?;
            if let Err(error) = host
                .refresh(current.clone())
                .recv()
                .map_err(|e| e.to_string())?
            {
                attempted_storage = host.rebuild_finish(false, pending.clone())?;
                return Err(error);
            }
            let built = worker.build_model(&current, false);
            let successful = built.as_ref().is_ok_and(|v| v["ok"] == true);
            let storage = host.rebuild_finish(successful, pending)?;
            attempted_storage = storage.clone();
            let response = built?;
            if storage["committed"] != true {
                return Err(storage["error"]
                    .as_str()
                    .or_else(|| response["error"].as_str())
                    .unwrap_or("Saved rebuild aborted before publication")
                    .to_owned());
            }
            if !successful {
                return Err(response["error"]
                    .as_str()
                    .unwrap_or("Saved model rebuild failed")
                    .into());
            }
            let mut status = shared.status.lock().unwrap();
            status.module_failures =
                serde_json::from_value(response["module_failures"].clone()).unwrap_or_default();
            Ok(
                json!({"status":"success","revision":files.revision().map_err(|e|e.to_string())?,"modules":storage["modules"],"modules_executed":storage["modules"].as_array().map_or(0,Vec::len),"new_cells":storage["cells_created"],"writes":storage["writes"],"write_tables":storage["write_tables"],"deleted_cells":storage["cells_deleted"],"memo_hits":storage["memo_hits"].as_u64().unwrap_or(0),"barriers":storage["barriers"].as_u64().unwrap_or(0),"parsed":typeql_protocol::lua::parse_work()-parsed,"factory_calls":response["wave"]["factories_executed"].as_u64().unwrap_or(0),"constructor_calls":response["wave"]["constructors_executed"].as_u64().unwrap_or(0)}),
            )
        })();
        {
            let mut status = shared.status.lock().unwrap();
            if result.is_err() {
                if let Err(error) = files.clear_redundant_pending() {
                    eprintln!("typeql: cannot reconcile rolled-back saves: {error}");
                }
            }
            status.active_pending.clear();
            status.running = None;
            status.completed = attempt;
            status.completed_generation = generation;
            status.error = result.as_ref().err().cloned();
            if did_build && result.is_ok() {
                status.builds += 1;
            }
            status.report = match result {
                Ok(report) => report,
                Err(error) => {
                    json!({"status":"failed","error":error,"revision":files.revision().unwrap_or(0),"modules":attempted_storage["modules"].as_array().cloned().unwrap_or_default(),"modules_executed":attempted_storage["modules"].as_array().map_or(0,Vec::len),"new_cells":attempted_storage["cells_created"].as_u64().unwrap_or(0),"writes":attempted_storage["writes"].as_u64().unwrap_or(0),"write_tables":attempted_storage["write_tables"].as_object().cloned().unwrap_or_default(),"deleted_cells":attempted_storage["cells_deleted"].as_u64().unwrap_or(0),"memo_hits":attempted_storage["memo_hits"].as_u64().unwrap_or(0),"barriers":attempted_storage["barriers"].as_u64().unwrap_or(0),"parsed":typeql_protocol::lua::parse_work()-parsed})
                }
            };
            shared.wake.notify_all();
        }
        if did_build {
            publish(
                &shared,
                json!({"jsonrpc":"2.0","method":"$/progress","params":{"token":"typeql-model","value":{"kind":"end"}}}),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fixture {
        root: PathBuf,
        model: Arc<ModelBuilder>,
    }
    impl Fixture {
        fn new() -> Self {
            let root =
                std::env::temp_dir().join(format!("typeql-saved-builder-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&root).unwrap();
            let library = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
            std::fs::write(
                root.join("typeql.json"),
                json!({"library":library,"entrypoint":"project"}).to_string(),
            )
            .unwrap();
            std::fs::write(
                root.join("project.lua"),
                "local tq=require('typeql');return function() return {project=tq.project()} end",
            )
            .unwrap();
            let model = ModelBuilder::owned(Workspace::load(&root).unwrap()).unwrap();
            Self { root, model }
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            self.model.shutdown();
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
    #[test]
    fn wait_checks_newly_observed_inputs_before_returning_ready() {
        let fixture = Fixture::new();
        fixture.model.wait(|| false).unwrap();
        let revision = fixture.model.report().unwrap()["revision"].clone();
        let path = fixture.root.join("project.lua");
        std::fs::write(&path,"local tq=require('typeql');return function() return {project=tq.project(),value=tq.String} end").unwrap();
        fixture.model.did_save(&path);
        fixture.model.wait(|| false).unwrap();
        assert!(fixture.model.report().unwrap()["revision"].as_u64() > revision.as_u64());
        assert!(fixture.model.report().unwrap()["pending"]
            .as_object()
            .unwrap()
            .is_empty());
    }
    #[test]
    fn saved_checks_stamps_synchronously_and_preserves_the_accepted_version() {
        let fixture = Fixture::new();
        fixture.model.wait(|| false).unwrap();
        let before = fixture.model.report().unwrap();
        let path = fixture.root.join("project.lua");
        let original = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("-- saved trivia\n{original}")).unwrap();
        fixture.model.did_save(&path);
        let pending = fixture.model.report().unwrap();
        assert_eq!(pending["revision"], before["revision"]);
        assert_eq!(pending["parse_work"], before["parse_work"]);
        assert!(!pending["pending"].as_object().unwrap().is_empty());
        std::fs::write(&path, original).unwrap();
        fixture.model.did_save(&path);
        assert!(fixture.model.report().unwrap()["pending"]
            .as_object()
            .unwrap()
            .is_empty());
    }
}
