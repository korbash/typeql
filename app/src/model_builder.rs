//! The workspace owns one saved model. Notifications record hashes; requests build.
use crate::saved::RequestFailure;
use crate::{
    engine_host::Host,
    saved::{self, CliRequest, SavedReply, SavedRequest},
    worker::Worker,
    workspace::Workspace,
};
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
#[derive(Default)]
struct Status {
    generation: u64,
    demanded: u64,
    completed: u64,
    running: Option<(u64, u64)>,
    active_pending: BTreeMap<String, Option<String>>,
    completed_generation: u64,
    error: Option<RequestFailure>,
    terminal_error: Option<RequestFailure>,
    builds: u64,
    report: Value,
    operations: VecDeque<SavedOperation>,
    active_operation: Option<Arc<AtomicBool>>,
}
type Answer = Arc<Mutex<Option<Result<SavedReply, RequestFailure>>>>;
/// Queries are answered on the builder thread after the rebuild they waited
/// for (architecture §6.4): one queue per workspace, one Lua executor.
struct SavedOperation {
    request: SavedRequest,
    cancel: Arc<AtomicBool>,
    answer: Answer,
}
struct Shared {
    status: Mutex<Status>,
    wake: Condvar,
    stop: Arc<AtomicBool>,
    #[cfg(test)]
    panic_in_module: Arc<AtomicBool>,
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
impl ModelBuilder {
    pub fn shared(workspace: Workspace) -> Result<Arc<Self>, String> {
        let projects = PROJECTS.get_or_init(Default::default);
        let existing = projects
            .lock()
            .unwrap()
            .get(&workspace.root)
            .and_then(Weak::upgrade);
        if let Some(model) = existing.filter(|model| model.is_alive()) {
            return Ok(model);
        }
        workspace.verify()?;
        let remote = crate::workspace_owner::Client::connect(&workspace)?;
        let model = Arc::new(Self {
            host: Host::remote(remote.clone()),
            workspace,
            shared: Arc::new(Shared {
                status: Default::default(),
                wake: Condvar::new(),
                stop: Arc::new(AtomicBool::new(false)),
                #[cfg(test)]
                panic_in_module: Default::default(),
            }),
            thread: Mutex::new(None),
            watcher: Mutex::new(None),
            remote: Some(remote),
            model_inputs: None,
        });
        let mut projects = projects.lock().unwrap();
        // Owner startup is serialized across processes by the per-workspace lock.
        if let Some(existing) = projects
            .get(&model.workspace.root)
            .and_then(Weak::upgrade)
            .filter(|model| model.is_alive())
        {
            return Ok(existing);
        }
        projects.insert(model.workspace.root.clone(), Arc::downgrade(&model));
        Ok(model)
    }
    #[cfg(test)]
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
            #[cfg(test)]
            panic_in_module: Default::default(),
        });
        // Startup only compares saved bytes. The semantic scanner runs at a request barrier.
        let files = host.saved_files().ok_or("Missing saved file controller")?;
        let mut paths = files.paths().map_err(|e| e.to_string())?;
        if let Some(path) = workspace.entrypoint_path() {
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
            .spawn(move || {
                if let Err(error) = saved::catch_request_panic("Model builder", || {
                    manage(project, worker_host, run.clone(), inputs)
                }) {
                    let mut status = run.status.lock().unwrap_or_else(|error| error.into_inner());
                    status.running = None;
                    status.active_pending.clear();
                    status.operations.clear();
                    if let Some(cancel) = status.active_operation.take() {
                        cancel.store(true, Ordering::Release);
                    }
                    status.report =
                        json!({"status":"failed","error":error.message,"reason":error.reason});
                    status.terminal_error = Some(error);
                    run.status.clear_poison();
                    run.stop.store(true, Ordering::Release);
                    run.wake.notify_all();
                }
            })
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
    #[cfg(test)]
    pub(crate) fn with_status_lock<T>(&self, run: impl FnOnce() -> T) -> T {
        let _status = self.shared.status.lock().unwrap();
        run()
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
    pub fn wait(&self, cancel: impl Fn() -> bool) -> Result<(), RequestFailure> {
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
            if let Some(error) = &status.terminal_error {
                return Err(error.clone());
            }
            if saved::catch_request_panic("Owner request", &cancel)?
                || self.shared.stop.load(Ordering::Acquire)
            {
                return Err(RequestFailure::cancelled());
            }
            if status.completed >= ticket {
                return status.error.clone().map_or(Ok(()), Err);
            }
            status = self.shared.wake.wait(status).unwrap();
        }
    }
    pub(crate) fn execute_saved(
        &self,
        request: SavedRequest,
        cancel: impl Fn() -> bool,
    ) -> Result<SavedReply, RequestFailure> {
        if let Some(remote) = &self.remote {
            let reply = remote.call_until("execute_saved", saved::wire(request)?, cancel)?;
            return serde_json::from_value(reply).map_err(|error| error.to_string().into());
        }
        if !matches!(request, SavedRequest::Lua(CliRequest::Close { .. })) {
            if let SavedRequest::Diagnostic { path } = &request {
                self.did_save(Path::new(path))?;
            }
            self.wait(|| cancel())?;
        }
        let answer = Answer::default();
        let flag = Arc::new(AtomicBool::new(false));
        let mut status = self.shared.status.lock().unwrap();
        if let Some(error) = &status.terminal_error {
            return Err(error.clone());
        }
        if saved::catch_request_panic("Owner request", &cancel)?
            || self.shared.stop.load(Ordering::Acquire)
        {
            return Err(RequestFailure::cancelled());
        }
        status.operations.push_back(SavedOperation {
            request,
            cancel: flag.clone(),
            answer: answer.clone(),
        });
        self.shared.wake.notify_all();
        loop {
            if let Some(value) = answer.lock().unwrap().take() {
                return value;
            }
            if let Some(error) = &status.terminal_error {
                return Err(error.clone());
            }
            if saved::catch_request_panic("Owner request", &cancel)?
                || self.shared.stop.load(Ordering::Acquire)
            {
                flag.store(true, Ordering::Release);
                return Err(RequestFailure::cancelled());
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
    pub fn rebuild(&self, cancel: impl Fn() -> bool) -> Result<Value, RequestFailure> {
        if let Some(remote) = &self.remote {
            return remote.call_until("rebuild", Value::Null, cancel);
        }
        self.wait(cancel)?;
        let mut report = self.report()?;
        report["errors"] = saved::wire(
            self.host
                .published()?
                .diagnostics(None)
                .map_err(|error| error.to_string())?,
        )?;
        Ok(report)
    }
    pub fn report(&self) -> Result<Value, String> {
        if let Some(remote) = &self.remote {
            return remote.call("report", Value::Null);
        }
        let status = self.shared.status.lock().unwrap();
        let files = self.host.saved_files().unwrap();
        let published = self.host.published()?;
        let names = published.names().map_err(|error| error.to_string())?;
        let names = names
            .iter()
            .map(|(namespace, name, binding)| (namespace, name, binding.report()))
            .collect::<Vec<_>>();
        Ok(
            json!({"revision":files.revision().map_err(|e|e.to_string())?,"pending":files.pending().map_err(|e|e.to_string())?,"building":status.running.is_some(),"builds":status.builds,"attempt":status.report,"parse_work":typeql_protocol::lua::parse_work(),"cells":published.cells().map_err(|error|error.to_string())?,"names":names}),
        )
    }
    pub fn did_save(&self, path: &Path) -> Result<(), RequestFailure> {
        self.record_saved(vec![path.to_path_buf()])
    }
    /// Record reported and known paths plus discoveries in one transaction.
    /// This only records saved bytes for a subsequent request.
    pub fn did_change_files(&self, paths: Vec<PathBuf>) -> Result<(), RequestFailure> {
        if let Some(remote) = &self.remote {
            remote.call_until("saved", json!({"paths":paths,"discover":true}), || false)?;
            return Ok(());
        }
        let mut paths: BTreeSet<_> = paths.into_iter().collect();
        let files = self
            .host
            .saved_files()
            .ok_or("missing saved file controller")?;
        paths.extend(files.paths()?.into_iter().map(PathBuf::from));
        discover(&self.workspace.root, &self.workspace.root, &mut paths);
        self.record_saved(paths.into_iter().collect())
    }
    pub(crate) fn record_saved(&self, paths: Vec<PathBuf>) -> Result<(), RequestFailure> {
        if let Some(remote) = &self.remote {
            remote.call_until("saved", json!({"paths":paths}), || false)?;
            return Ok(());
        }
        let mut status = self.shared.status.lock().unwrap();
        let files = self
            .host
            .saved_files()
            .ok_or("missing saved file controller")?;
        let active = &status.active_pending;
        files.record_all(
            paths
                .iter()
                .map(|path| (path.as_path(), active.get(path.to_string_lossy().as_ref()))),
        )?;
        status.generation += 1;
        self.shared.wake.notify_all();
        Ok(())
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
        !self.shared.stop.load(Ordering::Acquire)
            && self.remote.as_ref().is_none_or(|r| r.is_alive())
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
fn manage(workspace: Workspace, host: Host, shared: Arc<Shared>, inputs: Option<Value>) {
    let builder = || {
        let mut worker = Worker::builder(host.clone());
        #[cfg(test)]
        {
            worker.panic_in_module = shared.panic_in_module.clone();
        }
        worker.set_environment(inputs.clone());
        worker.set_cancellation(shared.stop.clone());
        worker
    };
    let mut worker = builder();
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
                    let result = match saved::catch_request_panic("Saved request", || {
                        worker.query_saved(&workspace, task.request)
                    }) {
                        Ok(result) => result,
                        Err(error) => {
                            worker = builder();
                            Err(error)
                        }
                    };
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
        let mut attempted_storage = crate::engine_host::RebuildOutcome::default();
        let mut transaction = None;
        let result = saved::catch_request_panic(
            "Saved rebuild",
            || -> Result<Value, RequestFailure> {
                host.published()?;
                let pending = pending?;
                let revision = files.revision().map_err(|e| e.to_string())?;
                let known: BTreeSet<_> = files
                    .paths()
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .collect();
                let observed = workspace
                    .entrypoint_path()
                    .is_some_and(|path| known.contains(path.to_string_lossy().as_ref()));
                if pending.is_empty() && revision > 0 && observed {
                    return Ok(
                        json!({"status":"noop","revision":revision,"modules":[],"modules_executed":0,"new_cells":0,"writes":0,"write_tables":{},"deleted_cells":0,"memo_hits":0,"parsed":0}),
                    );
                }
                did_build = true;
                let current = Workspace::load(&workspace.root)?;
                current.verify()?;
                host.rebuild_begin()?;
                transaction = Some(pending.clone());
                host.refresh(current.clone())
                    .recv()
                    .map_err(|e| e.to_string())??;
                let built = worker.build_model(&current);
                let successful = built.is_ok();
                let storage = host.rebuild_finish(successful, pending);
                transaction = None;
                let storage = storage?;
                attempted_storage = storage.clone();
                let response = built?;
                if !storage.committed {
                    return Err(storage.error.map_or_else(
                        || "Saved rebuild aborted before publication".into(),
                        RequestFailure::from,
                    ));
                }
                Ok(
                    json!({"status":"success","revision":files.revision().map_err(|e|e.to_string())?,"modules":storage.modules,"modules_executed":storage.modules.len(),"new_cells":storage.storage.cells_created,"writes":storage.storage.writes,"write_tables":storage.storage.write_tables,"deleted_cells":storage.storage.cells_deleted,"memo_hits":storage.memo_hits,"parsed":typeql_protocol::lua::parse_work()-parsed,"factory_calls":response.factory_calls,"constructor_calls":response.constructor_calls}),
                )
            },
        );
        if let Some(pending) = transaction {
            match host.rebuild_finish(false, pending) {
                Ok(storage) => attempted_storage = storage,
                Err(error) => eprintln!("typeql: cannot abort interrupted rebuild: {error}"),
            }
        }
        let result = result.unwrap_or_else(|error| {
            worker = builder();
            Err(error)
        });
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
                    json!({"status":"failed","error":error.message,"reason":error.reason,"revision":files.revision().unwrap_or(0),"modules":attempted_storage.modules,"modules_executed":attempted_storage.modules.len(),"new_cells":attempted_storage.storage.cells_created,"writes":attempted_storage.storage.writes,"write_tables":attempted_storage.storage.write_tables,"deleted_cells":attempted_storage.storage.cells_deleted,"memo_hits":attempted_storage.memo_hits,"parsed":typeql_protocol::lua::parse_work()-parsed})
                }
            };
            shared.wake.notify_all();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    pub(crate) struct Fixture {
        pub(crate) root: PathBuf,
        pub(crate) model: Arc<ModelBuilder>,
    }
    impl Fixture {
        pub(crate) fn new() -> Self {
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
                "local tq=require('typeql');tq.namespace('fixture');return true",
            )
            .unwrap();
            let model = ModelBuilder::owned(Workspace::load(&root).unwrap()).unwrap();
            Self { root, model }
        }
    }
    #[test]
    fn module_build_panic_rolls_back_and_the_next_request_publishes_the_edit() {
        let fixture = Fixture::new();
        let before = fixture.model.rebuild(|| false).unwrap();
        let path = fixture.root.join("project.lua");
        std::fs::write(
            &path,
            "local tq=require('typeql');tq.namespace('fixture').edited=tq.String;return true",
        )
        .unwrap();
        fixture.model.did_save(&path).unwrap();
        fixture
            .model
            .shared
            .panic_in_module
            .store(true, Ordering::Release);
        let failure = fixture.model.rebuild(|| false).unwrap_err();
        assert_eq!(failure.reason, saved::FailureReason::Internal);
        assert!(failure
            .message
            .contains("injected panic after executing project"));
        let failed = fixture.model.report().unwrap();
        assert_eq!(failed["revision"], before["revision"]);
        assert_eq!(failed["names"], before["names"]);
        assert_eq!(failed["cells"], before["cells"]);
        assert_eq!(failed["building"], false);
        assert!(!failed["pending"].as_object().unwrap().is_empty());

        let repaired = fixture.model.rebuild(|| false).unwrap();
        assert!(repaired["revision"].as_u64() > before["revision"].as_u64());
        assert!(repaired["names"]
            .as_array()
            .unwrap()
            .iter()
            .any(|name| { name[0] == "fixture" && name[1] == "edited" }));
        assert!(repaired["pending"].as_object().unwrap().is_empty());
    }
    #[test]
    fn module_error_preserves_literal_runtime_error_and_traceback_text() {
        let fixture = Fixture::new();
        let path = fixture.root.join("project.lua");
        std::fs::write(
            &path,
            "error([[runtime error: legitimate\nstack traceback:\nliteral text]])",
        )
        .unwrap();
        fixture.model.did_save(&path).unwrap();
        let report = fixture.model.rebuild(|| false).unwrap();
        assert!(
            report["errors"].as_array().unwrap().iter().any(|error| {
                error["message"] == "runtime error: legitimate\nstack traceback:\nliteral text"
            }),
            "{report}"
        );
    }

    #[test]
    fn rethrown_lua_error_keeps_its_cell_after_its_source_line_moves() {
        use typeql_core::read_model::{InspectTarget, Inspection};
        let fixture = Fixture::new();
        let path = fixture.root.join("project.lua");
        let source = "local ok, failure = pcall(function()\n  error('rebroadcast cause')\nend)\nassert(not ok)\nerror(failure, 0)\n";
        let error_at = |source: &str| {
            std::fs::write(&path, source).unwrap();
            fixture.model.did_save(&path).unwrap();
            let report = fixture.model.rebuild(|| false).unwrap();
            assert_eq!(report["attempt"]["modules_executed"], 1);
            let Inspection::Names(names) = fixture
                .model
                .host
                .published()
                .unwrap()
                .inspect(InspectTarget::Diagnostics {
                    module: "project".into(),
                })
                .unwrap()
            else {
                panic!("expected saved module diagnostic names");
            };
            let [failure]: [_; 1] = names.into_values().flatten().collect::<Vec<_>>().try_into()
                .unwrap_or_else(|failures: Vec<_>| panic!("expected one diagnostic, got {}", failures.len()));
            (failure.cell, failure.message, saved::wire(failure.location).unwrap())
        };

        let (first, first_message, first_location) = error_at(source);
        let (second, second_message, second_location) =
            error_at(&format!("local moved = true\n\n{source}"));
        assert_eq!(first, second);
        assert_eq!(first_message.as_deref(), Some("rebroadcast cause"));
        assert_eq!(second_message, first_message);
        assert_eq!(first_location["line"], 2);
        assert_eq!(second_location["line"], 4);
        assert_eq!(second_location["path"], crate::platform::normalized(&path));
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
        std::fs::write(
            &path,
            "local tq=require('typeql');tq.namespace('fixture').value=tq.String;return true",
        )
        .unwrap();
        fixture.model.did_save(&path).unwrap();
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
        fixture.model.did_save(&path).unwrap();
        let pending = fixture.model.report().unwrap();
        assert_eq!(pending["revision"], before["revision"]);
        assert_eq!(pending["parse_work"], before["parse_work"]);
        assert!(!pending["pending"].as_object().unwrap().is_empty());
        std::fs::write(&path, original).unwrap();
        fixture.model.did_save(&path).unwrap();
        assert!(fixture.model.report().unwrap()["pending"]
            .as_object()
            .unwrap()
            .is_empty());
    }
}
