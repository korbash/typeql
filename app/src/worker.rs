//! The workspace executor runs Lua; request adapters forward saved operations.
use crate::deadline::{Budget, Deadline};
pub use crate::platform::file_uri;
use crate::{
    engine_host::{Endpoint, Host},
    model_builder::ModelBuilder,
    protocol::{read_message, write_message, Explorer},
    workspace::Workspace,
};
use serde_json::{json, Value};
#[cfg(unix)]
use std::os::{fd::AsRawFd, unix::process::CommandExt};
use std::{
    io::BufReader,
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};
pub const REQUEST_CANCELLED: &str = "TypeQL request cancelled";
pub const INPUTS_CHANGED: &str = "TypeQL inputs changed during request";
#[cfg(test)]
#[path = "worker/editor_snapshot_tests.rs"]
mod editor_snapshot_tests;

use crate::saved::{
    CliRequest, DiagnosticItem, DiagnosticReport, EditorRead, SavedReply, SavedRequest,
};
use typeql_core::read_model::{ExpressionRead, Namespace, Reference};

fn read_editor(host: &Host, workspace: &Workspace, request: EditorRead) -> Result<Value, String> {
    let EditorRead {
        path,
        presentation,
        probe,
        explorer,
    } = request;
    let empty = || presentation.operation().empty();
    let Some(probe) = probe else {
        return Ok(empty());
    };
    let (sdk_callables, sdk_exports) = match probe.reference.as_ref() {
        Some(Reference::Namespace {
            namespace: Namespace::Sdk,
            ..
        }) => crate::syntax::sdk_callables(&workspace.library),
        _ => (Vec::new(), Vec::new()),
    };
    let view = host
        .published()?
        .expression(ExpressionRead {
            path,
            expression: probe.expression,
            declaration: probe.declaration,
            reference: probe.reference,
            sdk_callables,
            sdk_exports,
        })
        .map_err(|error| error.to_string())?;
    Ok(crate::native_lsp::render(&presentation, &view, explorer.as_ref()).unwrap_or_else(empty))
}
fn receive_reply(
    output: &mpsc::Receiver<Result<Option<Value>, String>>,
    cancellation: Option<&Arc<AtomicBool>>,
    deadline: Option<Deadline>,
) -> Result<Value, String> {
    loop {
        if cancellation.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return Err(REQUEST_CANCELLED.into());
        }
        let wait = deadline.map_or(Duration::from_millis(2), |deadline| {
            deadline.remaining().min(Duration::from_millis(2))
        });
        // Even a zero-duration receive checks the ready queue first. A
        // completed reply is never replaced by a simultaneous budget expiry.
        match output.recv_timeout(wait) {
            Ok(Ok(Some(value))) => return Ok(value),
            Ok(Ok(None)) => return Err("Lua worker exited without a response".into()),
            Ok(Err(error)) => return Err(error),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("Lua worker response channel closed".into())
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(deadline) = deadline.filter(|d| d.expired()) {
                    return Err(deadline.reason.into());
                }
            }
        }
    }
}
struct Process {
    asynchronous_close: bool,
    child: Child,
    input: ChildStdin,
    output: mpsc::Receiver<Result<Option<Value>, String>>,
    reader: Option<std::thread::JoinHandle<()>>,
    host: Host,
    session: u64,
    project: std::path::PathBuf,
    entrypoint: String,
    resources: std::collections::BTreeMap<std::path::PathBuf, Option<crate::inputs::Stamp>>,
    environment: Value,
}
impl Drop for Process {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            libc::kill(-(self.child.id() as i32), libc::SIGKILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        if self.asynchronous_close {
            self.host.disconnect_async(self.session);
        } else {
            self.host.disconnect(self.session);
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}
impl Process {
    fn start(
        workspace: &Workspace,
        host: Host,
        restricted: bool,
        explorer: Option<&Explorer>,
        cancellation: Option<&Arc<AtomicBool>>,
        deadline: Option<Deadline>,
        environment: Option<&Value>,
    ) -> Result<Self, String> {
        let resources = resources(workspace)?;
        let endpoint = host
            .connect_cancellable(|| {
                cancellation.is_some_and(|flag| flag.load(Ordering::Acquire))
                    || deadline.is_some_and(Deadline::expired)
            })
            .map_err(|error| {
                if deadline.is_some_and(Deadline::expired)
                    && !cancellation.is_some_and(|flag| flag.load(Ordering::Acquire))
                {
                    deadline.unwrap().reason.to_owned()
                } else {
                    error
                }
            })?;
        let mut command = Command::new(crate::platform::worker_binary()?);
        if let Some(environment) = environment
            .filter(|value| !value["provider"].is_object())
            .and_then(Value::as_object)
        {
            command.env_clear().envs(
                environment
                    .iter()
                    .filter_map(|(name, value)| value.as_str().map(|value| (name, value))),
            );
        }
        workspace.configure(&mut command);
        if let Some(source) = environment.filter(|value| value["provider"].is_object()) {
            command.env("TYPEQL_INPUT_PROVIDER", source.to_string());
        }
        command
            .env("TYPEQL_ENGINE_SESSION", endpoint.session.to_string())
            .env("TYPEQL_LSP_RESTRICT", if restricted { "1" } else { "0" });
        if let Some(explorer) = explorer {
            command.env("TYPEQL_EXPLORER_URL", &explorer.url);
            if let Some(token) = &explorer.access_token {
                command.env("TYPEQL_EXPLORER_TOKEN", token);
            }
        }
        inherit(&mut command, &endpoint)?;
        let environment = environment
            .filter(|value| value["provider"].is_object())
            .cloned()
            .unwrap_or_else(|| command_environment_from(&command, environment));
        let mut child = command
            .arg("worker")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("cannot start Lua worker: {e}"))?;
        let session = endpoint.session;
        drop(endpoint);
        let input = child.stdin.take().unwrap();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let (send, output) = mpsc::channel();
        let thread = std::thread::spawn(move || loop {
            let response = read_message(&mut reader);
            let ended = !matches!(response, Ok(Some(_)));
            if send.send(response).is_err() || ended {
                break;
            }
        });
        Ok(Self {
            asynchronous_close: true,
            child,
            input,
            output,
            reader: Some(thread),
            host,
            session,
            project: workspace.root.clone(),
            entrypoint: workspace.entrypoint.clone(),
            resources,
            environment,
        })
    }
}
/// Snapshot the child's actual environment, including explicit removals.
pub(crate) fn command_environment(command: &Command) -> Value {
    command_environment_from(command, None)
}
fn command_environment_from(command: &Command, base: Option<&Value>) -> Value {
    let mut environment: std::collections::BTreeMap<String, String> = if let Some(base) =
        base.and_then(Value::as_object)
    {
        base.iter()
            .filter_map(|(name, value)| value.as_str().map(|value| (name.clone(), value.into())))
            .collect()
    } else {
        std::env::vars().collect()
    };
    for (name, value) in command.get_envs() {
        let name = name.to_string_lossy().into_owned();
        if let Some(value) = value {
            environment.insert(name, value.to_string_lossy().into_owned());
        } else {
            environment.remove(&name);
        }
    }
    json!(environment)
}
fn resources(
    workspace: &Workspace,
) -> Result<std::collections::BTreeMap<std::path::PathBuf, Option<crate::inputs::Stamp>>, String> {
    crate::inputs::stamps(
        &workspace.library.join("lua"),
        None,
        &[workspace.syntax_helper_path()],
    )
}
pub(crate) fn inherit(command: &mut Command, endpoint: &Endpoint) -> Result<(), String> {
    inherit_mode(command, endpoint, true)
}
fn inherit_mode(command: &mut Command, endpoint: &Endpoint, isolated: bool) -> Result<(), String> {
    #[cfg(unix)]
    {
        let fd = endpoint.stream.as_raw_fd();
        command.env("TYPEQL_ENGINE_FD", fd.to_string());
        if isolated {
            command.process_group(0);
        }
        let parent = std::process::id() as libc::pid_t;
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                #[cfg(target_os = "linux")]
                {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::getppid() != parent {
                        libc::_exit(1);
                    }
                }
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        command.env("TYPEQL_ENGINE_PIPE", &endpoint.pipe);
    }
    Ok(())
}
/// Exercise exactly the same Lua API through IPC, including the SDK specs.
/// The CLI worker shares its caller’s foreground terminal process group.
pub fn run_remote(
    workspace: &Workspace,
    command: &mut Command,
) -> Result<std::process::ExitStatus, String> {
    // An explicitly isolated test script has no saved workspace database to
    // share. Keep it independent from any installed workspace-owner version.
    let host = if std::env::var("TYPEQL_STORE_FILE").as_deref() == Ok(":memory:") {
        Host::start_owned(workspace.clone())?
    } else {
        Host::start(workspace.clone())?
    };
    let endpoint = host.connect()?;
    command.env("TYPEQL_ENGINE_SESSION", endpoint.session.to_string());
    inherit_mode(command, &endpoint, false)?;
    let engine = host.bind_script_environment(endpoint.session, command_environment(command))?;
    command
        .env("TYPEQL_ENGINE_SESSION", endpoint.session.to_string())
        .env("TYPEQL_ENGINE_ID", engine.to_string());
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let session = endpoint.session;
    drop(endpoint);
    #[cfg(unix)]
    let result = (|| -> Result<std::process::ExitStatus, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        runtime.block_on(async {
            use tokio::signal::unix::{signal, SignalKind};
            let mut interrupt = signal(SignalKind::interrupt()).map_err(|e| e.to_string())?;
            let mut terminate = signal(SignalKind::terminate()).map_err(|e| e.to_string())?;
            loop {
                if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                    return Ok(status);
                }
                tokio::select! {
                    _=interrupt.recv()=>{unsafe{libc::kill(child.id() as i32,libc::SIGINT);}},
                    _=terminate.recv()=>{unsafe{libc::kill(child.id() as i32,libc::SIGTERM);}},
                    _=tokio::time::sleep(Duration::from_millis(5))=>{},
                }
            }
        })
    })();
    #[cfg(not(unix))]
    let result = child.wait().map_err(|e| e.to_string());
    host.disconnect(session);
    let _ = host.stats();
    result
}
#[derive(Default)]
pub struct Worker {
    deadline: Option<Deadline>,
    retry_modules: std::collections::BTreeSet<String>,
    last_progress: Option<Instant>,
    wave: std::collections::BTreeMap<String, u64>,
    progress: Option<Arc<dyn Fn(usize, usize) + Send + Sync>>,
    environment: Option<Value>,
    restricted: bool,
    cancellation: Option<Arc<AtomicBool>>,
    process: Option<Process>,
    runtime: Option<Arc<ModelBuilder>>,
    builder_host: Option<Host>,
    module_failures: std::collections::BTreeMap<String, String>,
    executed_modules: std::collections::BTreeSet<String>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.process.take();
    }
}
impl Worker {
    #[cfg(test)]
    pub(crate) fn read_handle(&self) -> Option<Host> {
        Some(self.runtime.as_ref()?.host.clone())
    }
    fn wave_begin(&mut self, workspace: &Workspace) {
        self.wave.clear();
        self.executed_modules.clear();
        self.retry_failed_modules();
        self.last_progress = None;
        crate::journal::event(&workspace.root, "wave.begin", json!({}));
    }
    fn wave_end(&self, workspace: &Workspace) {
        crate::journal::event(&workspace.root, "wave.end", json!({"counts":self.wave}));
    }
    fn retry_failed_modules(&mut self) {
        // A failed wave can leave an older module export in its private layer.
        // Retry only when that module is needed; independent documents proceed.
        self.retry_modules
            .extend(std::mem::take(&mut self.module_failures).into_keys());
    }
    #[cfg(test)]
    pub(crate) fn progress(&mut self, notify: Arc<dyn Fn(usize, usize) + Send + Sync>) {
        self.progress = Some(notify);
    }
    fn report(&mut self, n: usize, m: usize) {
        let now = Instant::now();
        if n != m
            && self
                .last_progress
                .is_some_and(|last| now.duration_since(last) < Duration::from_millis(100))
        {
            return;
        }
        self.last_progress = Some(now);
        if let Some(notify) = &self.progress {
            notify(n, m);
        }
    }
    pub(crate) fn set_environment(&mut self, environment: Option<Value>) {
        if self.environment != environment {
            self.process = None;
            self.environment = environment;
        }
    }
    pub(crate) fn builder(host: Host) -> Self {
        let mut worker = Self::default();
        worker.builder_host = Some(host);
        worker.configure_editor_policy();
        worker
    }
    pub fn attach(&mut self, runtime: Arc<ModelBuilder>) {
        if self
            .runtime
            .as_ref()
            .is_some_and(|old| !Arc::ptr_eq(old, &runtime))
        {
            self.process = None;
        }
        self.runtime = Some(runtime);
    }
    pub fn configure_editor_policy(&mut self) {
        self.restricted = std::env::var("TYPEQL_LSP_RESTRICT").as_deref() == Ok("1")
            && std::env::var("TYPEQL_LSP_TRUST_PROJECT").as_deref() != Ok("1");
    }
    pub fn set_cancellation(&mut self, flag: Arc<AtomicBool>) {
        self.cancellation = Some(flag);
    }
    fn cancelled(&self) -> bool {
        self.cancellation
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
    }
    fn budget_expired(&self) -> bool {
        self.deadline.is_some_and(Deadline::expired)
    }
    fn runtime(&mut self, workspace: &Workspace) -> Result<Arc<ModelBuilder>, String> {
        if self
            .runtime
            .as_ref()
            .is_none_or(|runtime| !runtime.is_alive())
        {
            self.attach(ModelBuilder::shared(workspace.clone())?);
        }
        Ok(self.runtime.as_ref().unwrap().clone())
    }
    #[cfg(test)]
    pub fn prepare(&mut self, root: &Path, _explorer: Option<&Explorer>) {
        let result = (|| {
            let workspace = Workspace::load(root)?;
            self.runtime(&workspace)?.wait(|| self.cancelled())
        })();
        if let Err(error) = result {
            eprintln!("typeql: cannot prepare saved model: {error}");
        }
    }
    fn warm(
        &mut self,
        workspace: &Workspace,
        host: &Host,
        explorer: Option<&Explorer>,
    ) -> Result<bool, String> {
        if let Some(process) = &self.process {
            if process.project != workspace.root
                || process.entrypoint != workspace.entrypoint
                || resources(workspace)? != process.resources
            {
                self.process = None;
            }
        }
        let fresh = self.process.is_none();
        if fresh {
            self.process = Some(Process::start(
                workspace,
                host.clone(),
                self.restricted,
                explorer,
                self.cancellation.as_ref(),
                self.deadline,
                self.environment.as_ref().or_else(|| {
                    self.runtime
                        .as_ref()
                        .and_then(|runtime| runtime.model_inputs())
                }),
            )?);
        }
        Ok(fresh)
    }
    pub(crate) fn build_model(
        &mut self,
        workspace: &Workspace,
        _force: bool,
    ) -> Result<Value, String> {
        self.wave_begin(workspace);
        let previous = self.deadline;
        self.deadline = Some(previous.unwrap_or_else(|| Deadline::new(Budget::Rebuild)));
        let result = (|| {
            let host = self.builder_host.as_ref().unwrap().clone();
            self.modules(workspace, &host, None, true, false)?;
            let mut response = self.raw(workspace, &host, "model", json!({}), None, true)?;
            while response["ok"] == true && self.modules(workspace, &host, None, true, true)? {
                response = self.raw(workspace, &host, "model", json!({}), None, true)?;
            }
            if response["ok"] != true {
                if matches!(
                    response["code"].as_str(),
                    Some("resource-limit" | "input-conflict")
                ) {
                    return Err(response["error"]
                        .as_str()
                        .unwrap_or("Saved executor failed")
                        .into());
                }
                let error = response["error"]
                    .as_str()
                    .unwrap_or("Saved project failed")
                    .to_owned();
                if !self.module_failures.contains_key(&workspace.entrypoint) {
                    let path = crate::scheduler::module_path(workspace, &workspace.entrypoint)
                        .unwrap_or_else(|| {
                            workspace
                                .root
                                .join(workspace.entrypoint.replace('.', "/") + ".lua")
                        });
                    let recorded = self.raw(
                        workspace,
                        &host,
                        "module_error",
                        json!({"name":workspace.entrypoint,"path":path,"message":error}),
                        None,
                        true,
                    )?;
                    if recorded["ok"] != true {
                        return Err(recorded["error"]
                            .as_str()
                            .unwrap_or("Cannot record saved project error")
                            .into());
                    }
                    self.module_failures
                        .insert(workspace.entrypoint.clone(), error);
                }
                response["ok"] = json!(true);
            }
            response["wave"] = json!(self.wave);
            response["modules_executed"] = json!(self.executed_modules);
            response["module_failures"] = json!(self.module_failures);
            Ok(response)
        })();
        self.deadline = previous;
        self.wave_end(workspace);
        if let Err(error) = &result {
            crate::journal::event(&workspace.root, "wave.failed", json!({"reason":error}));
        }
        result
    }
    // A module is a publication boundary. Revalidate consumers after each child
    // commit; do not execute the initial transitive dirty list unconditionally.
    fn modules(
        &mut self,
        workspace: &Workspace,
        host: &Host,
        explorer: Option<&Explorer>,
        builder: bool,
        finalize: bool,
    ) -> Result<bool, String> {
        let mut did_work = false;
        let mut modules = Vec::new();
        for module in [workspace.entrypoint.clone()] {
            if let Some(path) = crate::scheduler::module_path(workspace, &module) {
                modules.push(json!({"name":module,"path":path}));
            }
        }
        let work = self.raw(
            workspace,
            host,
            "module_work",
            json!({"roots":modules,"finalize":finalize}),
            explorer,
            builder,
        )?;
        if work["ok"] != true {
            return Err(work["error"]
                .as_str()
                .unwrap_or("Cannot enumerate module work")
                .into());
        }
        let mut rows: Vec<typeql_core::lua_boundary::ModuleWork> =
            serde_json::from_value(work["result"].clone())
                .map_err(|error| format!("Invalid module work: {error}"))?;
        let mut total = rows.len();
        let mut failed = std::collections::BTreeMap::<String, String>::new();
        let mut completed = std::collections::BTreeSet::new();
        while !rows.is_empty() {
            let done = completed.len() + failed.len();
            total = total.max(done + rows.len());
            self.report(done, total);
            let mut selected = 0;
            let mut seen = std::collections::BTreeSet::new();
            while seen.insert(selected) {
                let dependency = rows[selected]
                    .inputs
                    .iter()
                    .find_map(|name| rows.iter().position(|row| row.name == *name));
                match dependency {
                    Some(index) => selected = index,
                    None => break,
                }
            }
            let module = rows.remove(selected);
            let name = module.name;
            let blocked = module
                .inputs
                .iter()
                .find_map(|name| failed.get(name).map(|error| (name, error)));
            let error = if let Some((_, error)) = blocked {
                Some(error.clone())
            } else {
                match self.raw(
                    workspace,
                    host,
                    "module",
                    json!({"name":name,"path":module.path,"model":true}),
                    explorer,
                    builder,
                ) {
                    Ok(result) if result["ok"] == true => None,
                    Ok(result) if result["code"] == "resource-limit" => {
                        return Err(result["error"]
                            .as_str()
                            .unwrap_or("Lua executor resource limit")
                            .into());
                    }
                    Ok(result) if result["code"] == "input-conflict" => {
                        return Err(INPUTS_CHANGED.into())
                    }
                    Ok(result) => Some(
                        result["error"]
                            .as_str()
                            .unwrap_or("Module calculation failed")
                            .to_owned(),
                    ),
                    Err(error) if error == REQUEST_CANCELLED || self.cancelled() => {
                        return Err(REQUEST_CANCELLED.into())
                    }
                    Err(error) => return Err(error),
                }
            };
            if let Some(error) = error {
                let recorded = self.raw(
                    workspace,
                    host,
                    "module_error",
                    json!({"name":name,"path":module.path,"message":error,"dependency":blocked.map(|(name, _)| name),"code":"module_failure"}),
                    explorer,
                    builder,
                )?;
                if recorded["ok"] != true {
                    return Err(recorded["error"]
                        .as_str()
                        .unwrap_or("Cannot record module failure")
                        .into());
                }
                failed.insert(name.clone(), error.clone());
                self.module_failures.insert(name.clone(), error.clone());
                crate::journal::event(
                    &workspace.root,
                    "module.failed",
                    json!({"name":name,"reason":error}),
                );
            } else {
                did_work = true;
                completed.insert(name);
            }
            // A failed module also changes its executable inputs. Check the
            // current queue before any consumer can reuse its cached output.
            let excluded = completed
                .iter()
                .chain(self.module_failures.keys())
                .collect::<Vec<_>>();
            let work = self.raw(
                workspace,
                host,
                "module_work",
                json!({"roots":modules,"exclude":excluded}),
                explorer,
                builder,
            )?;
            if work["ok"] != true {
                return Err(if work["code"] == "input-conflict" {
                    INPUTS_CHANGED.to_owned()
                } else {
                    work["error"]
                        .as_str()
                        .unwrap_or("Cannot revalidate module work")
                        .to_owned()
                });
            }
            rows = serde_json::from_value(work["result"].clone())
                .map_err(|error| format!("Invalid module work: {error}"))?;
        }
        self.report(total, total);
        Ok(did_work)
    }
    fn saved_runtime(&mut self, root: &Path) -> Result<Arc<ModelBuilder>, String> {
        let workspace = Workspace::load(root)?;
        workspace.verify()?;
        let runtime = self.runtime(&workspace)?;
        if self.cancelled() {
            return Err(REQUEST_CANCELLED.into());
        }
        Ok(runtime)
    }

    pub(crate) fn evaluate_saved(
        &mut self,
        root: &Path,
        request: SavedRequest,
    ) -> Result<SavedReply, String> {
        self.saved_runtime(root)?
            .execute_saved(request, || self.cancelled())
    }

    pub(crate) fn query_saved(
        &mut self,
        workspace: &Workspace,
        request: SavedRequest,
    ) -> Result<SavedReply, String> {
        let host = self
            .builder_host
            .as_ref()
            .ok_or("Only the workspace executor can run saved operations")?
            .clone();
        let core_error = |error: typeql_core::CoreError| error.to_string();
        match request {
            SavedRequest::Editor(request) => {
                read_editor(&host, workspace, request).map(SavedReply::Editor)
            }
            SavedRequest::Diagnostic { path } => {
                let (source, errors) = host
                    .published()?
                    .document_diagnostics(&path)
                    .map_err(core_error)?;
                let items = errors
                    .into_iter()
                    .map(|error| {
                        DiagnosticItem::new(
                            error.message,
                            error.range,
                            error.line.saturating_sub(1),
                        )
                    })
                    .collect();
                Ok(SavedReply::Diagnostic(DiagnosticReport {
                    source: Some(source),
                    items,
                }))
            }
            SavedRequest::Inspect(target) => host
                .published()?
                .inspect(target)
                .map(SavedReply::Inspection)
                .map_err(core_error),
            SavedRequest::InspectModel(selector) => host
                .published()?
                .inspect_model(selector)
                .map(SavedReply::ModelInspection)
                .map_err(core_error),
            SavedRequest::Schema => host
                .published()?
                .schema()
                .map(SavedReply::Schema)
                .map_err(core_error),
            SavedRequest::Explorer(request) => host
                .published()?
                .explorer(*request)
                .map(SavedReply::Explorer)
                .map_err(core_error),
            SavedRequest::Lua(request) => {
                self.run_cli(workspace, &host, request).map(SavedReply::Lua)
            }
        }
    }

    fn run_cli(
        &mut self,
        workspace: &Workspace,
        host: &Host,
        request: CliRequest,
    ) -> Result<Value, String> {
        let request = match request {
            CliRequest::Request { client, request } => json!({"client":client,"request":request}),
            CliRequest::Close { client } => json!({"client":client,"close":true}),
        };
        let previous = self.deadline;
        self.deadline = Some(if self.restricted {
            Deadline::new(Budget::Editor)
        } else {
            Deadline::for_operation("cli")
        });
        let response = self.raw(workspace, host, "cli", request, None, false);
        self.deadline = previous;
        let response = response?;
        if response["ok"] != true {
            return Err(response["error"]
                .as_str()
                .unwrap_or("Lua request failed")
                .into());
        }
        Ok(response.get("result").cloned().unwrap_or(Value::Null))
    }
    #[allow(clippy::too_many_arguments)]
    fn raw(
        &mut self,
        workspace: &Workspace,
        host: &Host,
        operation: &str,
        request: Value,
        explorer: Option<&Explorer>,
        builder: bool,
    ) -> Result<Value, String> {
        let previous = self.deadline;
        let policy = Deadline::for_operation(operation);
        self.deadline =
            Some(previous.map_or(
                policy,
                |outer| {
                    if outer.at < policy.at {
                        outer
                    } else {
                        policy
                    }
                },
            ));
        let result = self.raw_inner(workspace, host, operation, request, explorer, builder);
        self.deadline = previous;
        result
    }
    #[allow(clippy::too_many_arguments)]
    fn raw_inner(
        &mut self,
        workspace: &Workspace,
        host: &Host,
        operation: &str,
        request: Value,
        explorer: Option<&Explorer>,
        builder: bool,
    ) -> Result<Value, String> {
        let unit_started = Instant::now();
        crate::journal::event(
            &workspace.root,
            "worker.start",
            json!({"operation":operation}),
        );
        if self.cancelled() {
            return Err(REQUEST_CANCELLED.into());
        }
        self.warm(workspace, host, explorer)?;
        let mut process = self.process.take().unwrap();
        process.asynchronous_close = false;
        let session = process.session;
        let binding = host.bind_environment(session, builder, process.environment.clone());
        let result = (|| {
            let engine = loop {
                if self.cancelled() {
                    return Err(REQUEST_CANCELLED.into());
                }
                if self.budget_expired() {
                    return Err(self.deadline.unwrap().reason.into());
                }
                match binding.recv_timeout(Duration::from_millis(2)) {
                    Ok(result) => break result?,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(e) => return Err(e.to_string()),
                }
            };
            write_message(
                &mut process.input,
                &json!({"engine":engine.engine,"reset_binding":engine.reset,"operation":operation,"request":request,"report_model_inputs":true,"module_failures":self.module_failures,"retry_modules":self.retry_modules,"builder":builder}),
            )?;
            let deadline = self.deadline;
            receive_reply(&process.output, self.cancellation.as_ref(), deadline)
        })();
        if result.as_ref().is_ok_and(|value| value["ok"] == true) {
            self.process = Some(process);
        } else {
            drop(process);
        }
        if let Ok(value) = &result {
            if value["ok"] != true {
                crate::journal::event(
                    &workspace.root,
                    "worker.error",
                    json!({"operation":operation,"message":value["error"],"code":value["code"]}),
                );
            }
        }
        crate::journal::event(
            &workspace.root,
            "worker.stop",
            json!({"operation":operation,"elapsed_ms":unit_started.elapsed().as_millis(),"reason":match &result {Ok(v) if v["ok"]==true=>"completed",Ok(_)=>"calculation error",Err(e)=>e.as_str()},"storage":result.as_ref().ok().map(|v|&v["storage"])}),
        );
        if let Ok(value) = &result {
            for module in value["module_events"].as_array().into_iter().flatten() {
                if value["ok"] == true && module["executed"] == true {
                    if let Some(name) = module["name"].as_str() {
                        self.retry_modules.remove(name);
                        self.executed_modules.insert(name.into());
                    }
                }
                crate::journal::event(&workspace.root, "module", module.clone());
            }
        }
        let value = result?;
        *self.wave.entry("construction_barriers".into()).or_default() += value["transport"]
            ["construction_barriers"]
            .as_u64()
            .unwrap_or(0);
        for key in ["object_writes", "record_write_bytes"] {
            *self.wave.entry(key.into()).or_default() +=
                value["storage"][key].as_u64().unwrap_or(0);
        }
        *self.wave.entry("modules_executed".into()).or_default() += value["module_events"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| row["executed"] == true)
            .count() as u64;
        if value["ok"] == true {
            for key in ["constructors_executed", "constructor_memo_hits"] {
                *self.wave.entry(key.into()).or_default() += value[key].as_u64().unwrap_or(0);
            }
        }
        trace(operation, &value, Duration::ZERO);
        Ok(value)
    }
}
fn trace(operation: &str, response: &Value, elapsed: Duration) {
    if std::env::var_os("TYPEQL_STORAGE_TRACE").is_none() {
        return;
    }
    let t = &response["transport"];
    let exchange = t["exchange_ns"].as_u64().unwrap_or(0);
    let host = t["host_ns"].as_u64().unwrap_or(0);
    let wall = t["wall_ns"].as_u64().unwrap_or(elapsed.as_nanos() as u64);
    let mut counts: Vec<_> = t["methods"].as_object().into_iter().flatten().collect();
    counts.sort_by_key(|(_, v)| std::cmp::Reverse(v[0].as_u64().unwrap_or(0)));
    let top_count: Vec<_> = counts
        .iter()
        .take(10)
        .map(|(k, v)| json!({"method":k,"count":v[0],"host_ns":v[1]}))
        .collect();
    counts.sort_by_key(|(_, v)| std::cmp::Reverse(v[1].as_u64().unwrap_or(0)));
    let top_time: Vec<_> = counts
        .iter()
        .take(10)
        .map(|(k, v)| json!({"method":k,"count":v[0],"host_ns":v[1]}))
        .collect();
    eprintln!(
        "typeql-engine: {}",
        json!({"methods":t["methods"],"storage":response["storage"],"operation":operation,"error":response["error"],"calls":t["calls"],"construction_barriers":t["construction_barriers"],"construction_methods":t["construction_methods"],"sent_bytes":t["sent_bytes"],"received_bytes":t["received_bytes"],"host_ns":host,"transport_ns":exchange.saturating_sub(host),"lua_ns":wall.saturating_sub(exchange),"wall_ns":wall,"top_count":top_count,"top_time":top_time,"modules":response["module_events"]})
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        saved::EditorOperation,
        syntax::{self, Position},
    };
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use typeql_core::read_model::{InspectTarget, Inspection};

    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    #[derive(Clone)]
    struct EditorFixture {
        path: PathBuf,
        source: String,
        position: Position,
    }

    impl EditorFixture {
        fn evaluate(
            self,
            worker: &mut Worker,
            root: &Path,
            operation: EditorOperation,
            explorer: Option<&Explorer>,
        ) -> Result<Value, String> {
            let Some(hover) = syntax::hover(&self.source, self.position)? else {
                return Ok(operation.empty());
            };
            let request = EditorRead::hover_or_definition(
                operation,
                &hover,
                &self.path,
                &self.source,
                explorer,
            );
            worker
                .evaluate_saved(root, SavedRequest::Editor(request))?
                .wire()
        }
    }

    fn diagnostic(worker: &mut Worker, root: &Path, path: &Path) -> Value {
        worker
            .evaluate_saved(
                root,
                SavedRequest::Diagnostic {
                    path: crate::platform::normalized(path),
                },
            )
            .unwrap()
            .wire()
            .unwrap()
    }

    fn cell_result(host: &Host, cell: &str) -> Value {
        let Inspection::Cell(Some(cell)) = host
            .published()
            .unwrap()
            .inspect(InspectTarget::Cell { cell: cell.into() })
            .unwrap()
        else {
            panic!("missing Cell {cell}");
        };
        cell.result
    }

    struct Fixture {
        root: PathBuf,
    }

    fn copy_tree(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                copy_tree(&entry.path(), &to.join(entry.file_name()));
            } else {
                fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
            }
        }
    }

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "typeql-worker-test-{}-{}",
                std::process::id(),
                SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
            copy_tree(&repository.join("lua/typeql"), &root.join("lua/typeql"));
            // Use the matching debug helper prepared for app tests.
            // Copy it only into this fixture's isolated SDK.
            fs::create_dir_all(root.join("app/target/debug")).unwrap();
            fs::copy(
                repository.join(format!(
                    "app/target/debug/typeql-lsp{}",
                    std::env::consts::EXE_SUFFIX
                )),
                root.join(format!(
                    "app/target/debug/typeql-lsp{}",
                    std::env::consts::EXE_SUFFIX
                )),
            )
            .unwrap();
            fs::create_dir_all(root.join("lua/sample")).unwrap();
            fs::write(
                root.join("typeql.json"),
                r#"{"entrypoint":"sample.project"}"#,
            )
            .unwrap();
            fs::write(root.join("external.lua"), "return 'String'").unwrap();
            fs::write(
                root.join("lua/sample/project.lua"),
                r#"
local tq = require("typeql")
local field_type = require("external")
local count = io.open("builds", "a"); count:write("x"); count:close()
print("builder diagnostic")
local ns=tq.namespace('fixture')
ns.Model=tq.dimension(tq.String)
tq.use(ns)
ns.Model.with_namespace(ns):declare('field',tq[field_type])
local field=ns.Model.field
return true
"#,
            )
            .unwrap();
            Self { root }
        }

        fn builds(&self) -> usize {
            fs::read(self.root.join("builds")).unwrap().len()
        }

        fn hover(&self, worker: &mut Worker, source: &str, saved_inputs: Value) -> Value {
            for file in saved_inputs.as_array().into_iter().flatten() {
                if let (Some(uri), Some(source)) = (file["uri"].as_str(), file["source"].as_str()) {
                    let path = crate::platform::uri_path(uri).unwrap();
                    fs::write(&path, source).unwrap();
                    if let Some(runtime) = &worker.runtime {
                        runtime.did_save(&path);
                    }
                }
            }
            // An unchanged consumer is not saved again: saving registers a new
            // input revision even though no query reads it.
            let path = self.root.join("consumer.lua");
            if fs::read_to_string(&path).ok().as_deref() != Some(source) {
                fs::write(&path, source).unwrap();
                if let Some(runtime) = &worker.runtime {
                    runtime.did_save(&path);
                }
            }
            self.model_hover()
                .evaluate(worker, &self.root, EditorOperation::Hover, None)
                .unwrap()
        }
        fn hover_at(&self, worker: &mut Worker, file: &str, needle: &str) -> Value {
            self.request_at(file, needle)
                .evaluate(worker, &self.root, EditorOperation::Hover, None)
                .unwrap()
        }

        /// Queries read only the model (architecture §7); consumer.lua lies
        /// outside it. Hover the dimension `model` returned by the saved builder;
        /// its metric list shows the current `field` type.
        fn model_hover(&self) -> EditorFixture {
            let file = if self.root.join("lua/sample/project.lua").is_file() {
                "lua/sample/project.lua"
            } else {
                "sample/project.lua"
            };
            self.request_at(file, "Model=tq.dimension")
        }
        /// A request at the second character of `needle` in a saved model file.
        fn request_at(&self, file: &str, needle: &str) -> EditorFixture {
            let path = self.root.join(file);
            let source = fs::read_to_string(&path).unwrap();
            let offset = source.find(needle).unwrap() + 1;
            let prefix = &source[..offset];
            let position = Position {
                line: prefix.matches('\n').count(),
                character: prefix.rsplit('\n').next().unwrap().len(),
            };
            EditorFixture {
                path,
                source,
                position,
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if std::thread::panicking() {
                eprintln!("worker fixture retained at {}", self.root.display());
                return;
            }
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn saved_name_documentation_refreshes_without_executing_modules() {
        saved_name_documentation(false);
    }

    #[test]
    fn saved_name_documentation_keeps_explorer_links_after_metadata_edits() {
        saved_name_documentation(true);
    }

    fn saved_name_documentation(editor_links: bool) {
        let fixture = Fixture::new();
        let file = "lua/sample/project.lua";
        let path = fixture.root.join(file);
        let source = "local tq=require('typeql')\nlocal ns=tq.namespace('fixture')\nns.Model=tq.dimension(tq.Number)\nlocal Row=ns.Model.with_namespace(ns);Row:declare('raw',tq.String);local metric=Row.raw\n--- First export\nRow.first=metric\n--- Second export\nRow.second=metric\n--- Source fallback\nRow:declare('explicit',tq.Bool,{doc='Explicit parameter'})\nRow:declare('base',tq.Number)\ntq.use(ns)\nlocal calculated=ns.Model.base+1\n--- Calculated export\nRow.calculated=calculated\n--- Calculation alias\nRow.calculated_alias=calculated\n--- Multiline export\nRow:declare('multiline',\n tq.Number\n)\nfor i=1,2 do Row:declare(\"dynamic_\"..i,tq.String,{doc=\"Dynamic \"..i}) end\nRow.applied=ns.Model.first\nlocal explicit_doc=ns.Model.explicit\nreturn true\n";
        fs::write(&path, source).unwrap();
        let mut worker = Worker::default();
        let explorer = Explorer {
            url: "http://localhost:4311".into(),
            directory: String::new(),
            access_token: None,
        };
        let first = fixture
            .request_at(file, "first\n")
            .evaluate(
                &mut worker,
                &fixture.root,
                EditorOperation::Hover,
                Some(&explorer),
            )
            .unwrap();
        assert!(
            first["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("First export"),
            "{first}"
        );
        let hex = first["contents"]["value"]
            .as_str()
            .unwrap()
            .split("/c/")
            .nth(1)
            .unwrap()
            .split('?')
            .next()
            .unwrap();
        let bytes = hex
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect::<Vec<_>>();
        let address: Value = serde_json::from_slice(&bytes).unwrap();
        let open = json!({"args":["--explorer",json!({"method":"open","selector":{"saved":address}}).to_string()]});
        let host = worker.runtime.as_ref().unwrap().host.clone();
        let lookup = |name: &str| {
            host.published()
                .unwrap()
                .names()
                .unwrap()
                .into_iter()
                .find(|(namespace, key, _)| {
                    namespace == "fixture" && key.split('\0').next() == Some(name)
                })
                .unwrap()
                .2
        };
        let original = lookup("first");
        let cells = host.published().unwrap().cells().unwrap();
        let result = cell_result(&host, &original.cell.0);
        assert_eq!(original.cell.0, lookup("second").cell.0);
        assert_eq!(
            lookup("calculated").cell.0,
            lookup("calculated_alias").cell.0
        );
        assert_eq!(lookup("calculated").metadata.doc.as_deref(), Some("Calculated export"));
        assert_eq!(
            lookup("calculated_alias").metadata.doc.as_deref(),
            Some("Calculation alias")
        );
        assert_eq!(lookup("explicit").metadata.doc.as_deref(), Some("Explicit parameter"));
        assert_eq!(lookup("multiline").metadata.doc.as_deref(), Some("Multiline export"));
        for i in 1..=2 {
            assert_eq!(
                lookup(&format!("dynamic_{i}")).metadata.doc.as_deref(),
                Some(format!("Dynamic {i}").as_str())
            );
        }
        for (saved, expected) in [
            (
                source.replace("--- First export", "--- Изменено 🐾\n--- Second line"),
                json!("Изменено 🐾\nSecond line"),
            ),
            (source.replace("--- First export\n", ""), Value::Null),
            (
                source.replace("--- First export", "--- Added again"),
                json!("Added again"),
            ),
            (
                format!(
                    "-- moved line\n\n{}",
                    source.replace("--- First export", "--- 0")
                ),
                json!("0"),
            ),
            (source.replace("--- First export", "--- 1"), json!("1")),
            (
                source.replace("--- First export", "--- Detached\n"),
                Value::Null,
            ),
            (
                source.replace("--- Source fallback", "--- Changed ignored fallback"),
                json!("First export"),
            ),
            (
                source.replace("--- Source fallback\n", ""),
                json!("First export"),
            ),
        ] {
            fs::write(&path, &saved).unwrap();
            publish_saved_change(&worker, &path).unwrap();
            let report = rebuild_report(&worker);
            let hover = fixture.hover_at(&mut worker, file, "first\n");
            assert_eq!(report["modules_executed"], 0, "{report}");
            assert_eq!(report["new_cells"], 0, "{report}");
            assert_eq!(report["factory_calls"], 0, "{report}");
            assert_eq!(report["constructor_calls"], 0, "{report}");
            assert_eq!(lookup("first").metadata.doc.as_deref(), expected.as_str(), "{saved}");
            assert_eq!(lookup("second").metadata.doc.as_deref(), Some("Second export"));
            assert_eq!(lookup("explicit").metadata.doc.as_deref(), Some("Explicit parameter"));
            assert_eq!(lookup("multiline").metadata.doc.as_deref(), Some("Multiline export"));
            for i in 1..=2 {
                assert_eq!(
                    lookup(&format!("dynamic_{i}")).metadata.doc.as_deref(),
                    Some(format!("Dynamic {i}").as_str())
                );
            }
            let before_reads = host.stats().unwrap()["calls"].clone();
            if editor_links {
                let opened =
                    crate::requests::evaluate_explorer(&mut worker, &fixture.root, &open).unwrap();
                assert_eq!(opened["document"]["description"], expected);
                assert_eq!(
                    opened["document"]["definition"]["line"],
                    saved[..saved.find("Row.first=metric").unwrap()]
                        .matches('\n')
                        .count()
                        + 1
                );
            }
            let offset = saved.find("ns.Model.first").unwrap() + "ns.Model.".len();
            let prefix = &saved[..offset];
            let position = Position {
                line: prefix.matches('\n').count(),
                character: prefix.rsplit('\n').next().unwrap().len(),
            };
            let completion = EditorRead::completion(
                syntax::completion(&saved, position).unwrap().unwrap(),
                &path,
                &saved,
                None,
            );
            let completion = worker
                .evaluate_saved(&fixture.root, SavedRequest::Editor(completion))
                .unwrap()
                .wire()
                .unwrap();
            let item = completion["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["label"] == "first")
                .unwrap();
            if let Some(doc) = expected.as_str() {
                assert!(
                    item["documentation"]["value"]
                        .as_str()
                        .unwrap()
                        .contains(doc),
                    "{completion}"
                );
            }
            assert_eq!(
                before_reads,
                host.stats().unwrap()["calls"],
                "saved readers executed Lua operations"
            );
            if let Some(doc) = expected.as_str() {
                assert!(
                    hover["contents"]["value"].as_str().unwrap().contains(doc),
                    "{hover}"
                );
            }
            assert_eq!(cells, host.published().unwrap().cells().unwrap());
            assert_eq!(result, cell_result(&host, &original.cell.0));
        }
        let explicit_cell = lookup("explicit").cell.0;
        let explicit_result = cell_result(&host, &explicit_cell);
        let edited = source.replace("Explicit parameter", "Changed explicit parameter");
        fs::write(&path, &edited).unwrap();
        publish_saved_change(&worker, &path).unwrap();
        fixture.hover_at(&mut worker, file, "explicit\nreturn");
        assert_eq!(
            lookup("explicit").metadata.doc.as_deref(),
            Some("Changed explicit parameter")
        );
        assert_eq!(lookup("explicit").cell.0, explicit_cell);
        assert_eq!(cell_result(&host, &explicit_cell), explicit_result);
        let mut unsaved = fixture.request_at(file, "explicit\nreturn");
        unsaved.source = edited.replace("Changed explicit parameter", "Unsaved explicit parameter");
        let hover = unsaved
            .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None)
            .unwrap();
        assert!(
            hover["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("Changed explicit parameter"),
            "{hover}"
        );
        assert_eq!(
            lookup("explicit").metadata.doc.as_deref(),
            Some("Changed explicit parameter")
        );
    }

    #[test]
    fn saved_explorer_link_uses_selected_name_and_reads_without_lua_or_bindings() {
        let fixture = Fixture::new();
        let file = "lua/sample/project.lua";
        let source="local tq=require('typeql')\nlocal ns=tq.namespace('fixture')\nns.Model=tq.dimension(tq.Number)\nns.Model.with_namespace(ns):declare('raw',tq.String)\nlocal metric=ns.Model.with_namespace(ns).raw\n--- First export\nns.Model.with_namespace(ns).first=metric\n--- Second export\nns.Model.with_namespace(ns).second=metric\ntq.use(ns)\nns.applied=ns.Model.first\nreturn true\n";
        fs::write(fixture.root.join(file), source).unwrap();
        let explorer = Explorer {
            url: "http://localhost:4311".into(),
            directory: String::new(),
            access_token: None,
        };
        let mut worker = Worker::default();
        let mut addresses = Vec::new();
        for (name, needle) in [
            ("first", "first=metric"),
            ("second", "second=metric"),
            ("first", "first\nreturn"),
        ] {
            let hover = fixture
                .request_at(file, needle)
                .evaluate(
                    &mut worker,
                    &fixture.root,
                    EditorOperation::Hover,
                    Some(&explorer),
                )
                .unwrap();
            let text = hover["contents"]["value"].as_str().unwrap_or("");
            let hex = text
                .split("/c/")
                .nth(1)
                .unwrap_or_else(|| panic!("missing saved link: {hover}"))
                .split('?')
                .next()
                .unwrap();
            let bytes = hex
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect::<Vec<_>>();
            let address: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(address["name"], name);
            addresses.push(address);
        }
        assert_eq!(addresses[0]["cell"], addresses[1]["cell"]);
        assert_eq!(
            addresses[0], addresses[2],
            "receiver application links the selected declaration"
        );
        let host = worker.runtime.as_ref().unwrap().host.clone();
        let before = host.published().unwrap().cells().unwrap();
        let calls = host.stats().unwrap()["calls"].clone();
        let open = |address: &Value| json!({"args":["--explorer",json!({"method":"open","selector":{"saved":address},"options":{"kind":"graph","direction":"out","depth":1}}).to_string()]});
        for (address, line) in [(&addresses[0], 7), (&addresses[1], 9)] {
            let opened =
                crate::requests::evaluate_explorer(&mut worker, &fixture.root, &open(address))
                    .unwrap();
            assert_eq!(opened["document"]["saved"], *address);
            assert_eq!(
                opened["document"]["description"],
                if line == 7 {
                    "First export"
                } else {
                    "Second export"
                },
                "documentation belongs to the selected Name"
            );
            assert_eq!(opened["document"]["definition"]["line"], line);
            assert_eq!(opened["document"]["typeLabel"], "String");
            assert!(opened["document"]["source"]["name"].as_str().is_some());
        }
        assert_eq!(before, host.published().unwrap().cells().unwrap());
        assert_eq!(
            calls,
            host.stats().unwrap()["calls"],
            "saved reads executed Lua engine operations"
        );
        assert_eq!(rebuild_report(&worker)["modules_executed"], 0);
        // This is recorded by the old raw Lua path and stays untouched by reads.
        assert!(
            worker.process.is_none(),
            "saved reads launched a Lua request process"
        );
        let locator = json!({"locator":{"uri":"file:///old.lua","position":{"line":0,"character":0},"anchor":"0000000000000000"}});
        let old =
            json!({"args":["--explorer",json!({"method":"open","selector":locator}).to_string()]});
        assert!(
            crate::requests::evaluate_explorer(&mut worker, &fixture.root, &old)
                .unwrap_err()
                .contains("временно недоступны")
        );
        let ambiguous = json!({"args":["--explorer",json!({"method":"open","selector":{"saved":addresses[0],"path":"fixture.first"}}).to_string()]});
        assert!(
            crate::requests::evaluate_explorer(&mut worker, &fixture.root, &ambiguous)
                .unwrap_err()
                .contains("Неоднозначная ссылка")
        );
        let compile =
            json!({"args":["--compile",json!({"selector":{"saved":addresses[0]}}).to_string()]});
        assert!(
            crate::requests::evaluate_explorer(&mut worker, &fixture.root, &compile)
                .unwrap_err()
                .contains("SQL")
        );
        fs::write(fixture.root.join("consumer.lua"), source).unwrap();
        assert!(fixture
            .request_at("consumer.lua", "first=metric")
            .evaluate(
                &mut worker,
                &fixture.root,
                EditorOperation::Hover,
                Some(&explorer)
            )
            .unwrap()
            .is_null());
        let edited = source.replace(".first=metric", ".first=true");
        fs::write(fixture.root.join(file), edited).unwrap();
        publish_saved_change(&worker, &fixture.root.join(file)).unwrap();
        assert!(crate::requests::evaluate_explorer(
            &mut worker,
            &fixture.root,
            &open(&addresses[0])
        )
        .unwrap_err()
        .contains("удалено или изменено"));
        assert_eq!(
            crate::requests::evaluate_explorer(&mut worker, &fixture.root, &open(&addresses[1]))
                .unwrap()["document"]["typeLabel"],
            "String"
        );
    }

    const SOURCE: &str = "local p = require('sample.project')()\nlocal value = p.base.Model.field\nlocal result = value\n";

    fn publish_saved_change(worker: &Worker, path: &Path) -> Result<(), String> {
        let runtime = worker.runtime.as_ref().expect("initialized saved builder");
        runtime.did_save(path);
        runtime.wait(|| false)
    }

    fn save_and_rebuild(
        worker: &mut Worker,
        root: &Path,
        documents: &std::collections::HashMap<String, crate::requests::Document>,
    ) -> Result<(), String> {
        for (uri, document) in documents {
            let path = crate::platform::uri_path(uri)?;
            fs::write(&path, &document.text).map_err(|e| e.to_string())?;
            if let Some(runtime) = &worker.runtime {
                runtime.did_save(&path);
            }
        }
        worker
            .saved_runtime(root)
            .and_then(|runtime| runtime.rebuild(|| worker.cancelled()))
            .map(|_| ())
    }
    fn rebuild_report(worker: &Worker) -> Value {
        worker.runtime.as_ref().unwrap().report().unwrap()["attempt"].clone()
    }
    #[test]
    fn completed_reply_wins_at_the_deadline_and_cancellation_is_explicit() {
        let (send, receive) = mpsc::channel();
        let expired = Instant::now() - Duration::from_millis(1);
        send.send(Ok(Some(json!({"ok":true})))).unwrap();
        assert_eq!(
            receive_reply(
                &receive,
                None,
                Some(Deadline {
                    at: expired,
                    reason: "budget"
                })
            )
            .unwrap(),
            json!({"ok":true})
        );
        assert_eq!(
            receive_reply(
                &receive,
                None,
                Some(Deadline {
                    at: expired,
                    reason: "budget"
                })
            )
            .unwrap_err(),
            "budget"
        );
        send.send(Ok(Some(json!({"ok":true})))).unwrap();
        let cancel = Arc::new(AtomicBool::new(true));
        assert_eq!(
            receive_reply(&receive, Some(&cancel), None).unwrap_err(),
            REQUEST_CANCELLED
        );
    }

    #[test]
    fn progress_is_rate_limited_and_keeps_the_final_count() {
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let collected = events.clone();
        let mut worker = Worker::default();
        worker.progress(Arc::new(move |n, m| collected.lock().unwrap().push((n, m))));
        for n in 0..=34_077 {
            worker.report(n, 34_077);
        }
        let events = events.lock().unwrap();
        assert_eq!(events.first(), Some(&(0, 34_077)));
        assert_eq!(events.last(), Some(&(34_077, 34_077)));
        assert!(
            events.len() < 100,
            "{} progress messages for one tight loop",
            events.len()
        );
    }

    #[test]
    fn restricted_background_model_times_out_and_the_queue_can_continue() {
        let fixture = Fixture::new();
        fs::write(
            fixture.root.join("lua/sample/project.lua"),
            "while true do end",
        )
        .unwrap();
        let workspace = Workspace::load(&fixture.root).unwrap();
        let host = Host::start_owned(workspace.clone()).unwrap();
        let mut worker = Worker::builder(host.clone());
        worker.restricted = true;
        host.rebuild_begin().unwrap();
        host.refresh(workspace.clone()).recv().unwrap().unwrap();
        worker.deadline = Some(Deadline {
            at: Instant::now() + Duration::from_secs(1),
            reason: "Lua worker timed out",
        });
        assert_eq!(
            worker.build_model(&workspace, false).unwrap_err(),
            "Lua worker timed out"
        );
        host.rebuild_finish(false, Default::default()).unwrap();
        fs::write(
            fixture.root.join("lua/sample/project.lua"),
            "local tq=require('typeql');tq.namespace('fixture');return true",
        )
        .unwrap();
        host.rebuild_begin().unwrap();
        host.refresh(workspace.clone()).recv().unwrap().unwrap();
        worker.deadline = None;
        let response = worker.build_model(&workspace, false).unwrap();
        assert_eq!(response["ok"], true, "{response}");
        host.rebuild_finish(true, Default::default()).unwrap();
    }

    #[test]
    fn saved_failure_before_late_import_keeps_original_cause_and_repairs() {
        for (failure, cause) in [
            (
                "error('failure before late import')",
                "failure before late import",
            ),
            ("Row.field=Row.field", "duplicate export fixture.field"),
        ] {
            let fixture = Fixture::new();
            let path = fixture.root.join("lua/sample/project.lua");
            let valid = "local count=assert(io.open('builds','a'));count:write('x');count:close()\nlocal tq=require('typeql')\nlocal ns=tq.namespace('fixture')\nns.Model=tq.dimension(tq.String)\nlocal Row=ns.Model.with_namespace(ns);Row:declare('field',tq.String)\nRow.applied=ns.Model.field\ntq.use(ns)\ntq.use(ns,{only={'field'}})\nreturn true\n";
            fs::write(&path, valid).unwrap();
            let mut worker = Worker::default();
            let initial = fixture.hover_at(
                &mut worker,
                "lua/sample/project.lua",
                "applied=ns.Model.field",
            );
            assert!(initial.to_string().contains("String"), "{initial}");
            assert_eq!(fixture.builds(), 1);
            let broken = valid.replace("tq.use(ns)", &format!("{failure}\ntq.use(ns)"));
            fs::write(&path, &broken).unwrap();
            publish_saved_change(&worker, &path).unwrap();
            let rebuilt = worker.runtime.as_ref().unwrap().rebuild(|| false).unwrap();
            assert_eq!(fixture.builds(), 2);
            assert!(rebuilt["errors"].to_string().contains(cause), "{rebuilt}");
            let diagnostics = diagnostic(&mut worker, &fixture.root, &path);
            assert!(diagnostics.to_string().contains(cause), "{diagnostics}");
            let unavailable = fixture
                .request_at("lua/sample/project.lua", "applied=ns.Model.field")
                .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None);
            if failure.starts_with("error") {
                let error = unavailable.unwrap_err();
                assert!(error.contains(cause), "{error}");
                let saved = diagnostic(&mut worker, &fixture.root, &path);
                assert!(saved.to_string().contains(cause), "{saved}");
            } else {
                assert!(unavailable.unwrap().to_string().contains("String"));
                assert_eq!(
                    diagnostics["items"].as_array().unwrap().len(),
                    1,
                    "{diagnostics}"
                );
            }
            fs::write(
                &path,
                valid.replace("declare('field',tq.String)", "declare('field',tq.Number)"),
            )
            .unwrap();
            publish_saved_change(&worker, &path).unwrap();
            let repaired = fixture.hover_at(
                &mut worker,
                "lua/sample/project.lua",
                "applied=ns.Model.field",
            );
            assert_eq!(fixture.builds(), 3);
            assert!(repaired.to_string().contains("Number"), "{repaired}");
            let diagnostics = diagnostic(&mut worker, &fixture.root, &path);
            assert_eq!(diagnostics["items"], json!([]), "{diagnostics}");
        }
    }

    #[test]
    fn repaired_disk_module_is_not_poisoned_by_previous_wave_failure() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        fixture.hover(&mut worker, SOURCE, json!([]));
        let path = fixture.root.join("external.lua");
        fs::write(&path, "error('broken module')").unwrap();
        publish_saved_change(&worker, &path).unwrap();
        assert!(
            worker.runtime.as_ref().unwrap().rebuild(|| false).unwrap()["errors"]
                .to_string()
                .contains("broken module")
        );
        let independent = fixture.root.join("independent.lua");
        fs::write(&independent, "local value=1\nreturn value").unwrap();
        assert_eq!(
            diagnostic(&mut worker, &fixture.root, &independent)["items"],
            json!([])
        );
        fs::write(&path, "return 'Number'").unwrap();
        publish_saved_change(&worker, &path).unwrap();
        let repaired = fixture.hover(&mut worker, SOURCE, json!([]));
        assert!(
            repaired["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("Number"),
            "{repaired}"
        );
    }

    #[test]
    fn saved_editor_roles_and_derived_provenance_use_declarations() {
        let fixture = Fixture::new();
        let path = fixture.root.join("lua/sample/project.lua");
        let source = "local tq=require('typeql')\nlocal ns=tq.namespace('fixture')\nns.Model=tq.dimension(tq.Number)\ntq.use(ns)\nlocal model=ns.Model.with_namespace(ns)\nmodel:declare('field',tq.String)\nns.View=model:filter(model.field:eq('x'))\nlocal value=ns.View.field\nreturn ns.View\n";
        fs::write(&path, source).unwrap();
        let mut worker = Worker::default();
        for (needle, expected) in [
            ("Model=tq.dimension", "**dimension:**"),
            ("field\nreturn", "**Binding:** [`fixture.field`]"),
        ] {
            let offset = source.find(needle).unwrap() + 1;
            let prefix = &source[..offset];
            let position = Position {
                line: prefix.bytes().filter(|b| *b == b'\n').count(),
                character: prefix.rsplit('\n').next().unwrap().encode_utf16().count(),
            };
            let request = EditorFixture {
                path: path.clone(),
                source: source.to_owned(),
                position,
            };
            let hover = request
                .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None)
                .unwrap();
            assert!(
                hover["contents"]["value"]
                    .as_str()
                    .is_some_and(|text| text.contains(expected)),
                "{needle}: {hover}"
            );
        }
    }

    #[test]
    fn ready_declarations_and_dependency_edits_invalidate_presentations() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        let request = fixture.model_hover();
        let expected = request
            .clone()
            .evaluate(
                &mut worker,
                &fixture.root,
                EditorOperation::Definition,
                None,
            )
            .unwrap();
        assert!(!expected.is_null());
        let before = worker.runtime.as_ref().unwrap().report().unwrap()["revision"].clone();
        let direct = request
            .evaluate(
                &mut worker,
                &fixture.root,
                EditorOperation::Definition,
                None,
            )
            .unwrap();
        assert_eq!(direct, expected);
        assert_eq!(
            worker.runtime.as_ref().unwrap().report().unwrap()["revision"],
            before
        );
        assert_eq!(rebuild_report(&worker)["modules_executed"], 0);
        let first = fixture.hover(&mut worker, SOURCE, json!([]));
        assert!(first["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("String"));
        let repeated = fixture.hover(&mut worker, SOURCE, json!([]));
        assert_eq!(first, repeated);
        fs::write(fixture.root.join("external.lua"), "return 'Number'").unwrap();
        publish_saved_change(&worker, &fixture.root.join("external.lua")).unwrap();
        assert!(
            fixture.hover(&mut worker, SOURCE, json!([]))["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("Number"),
            "{}",
            fixture.hover(&mut worker, SOURCE, json!([]))
        );
    }

    #[test]
    fn cancellation_kills_only_the_request_and_preserves_the_saved_engine() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        fixture.hover(&mut worker, SOURCE, json!([]));
        let model = worker.runtime.as_ref().unwrap().clone();
        let before = model.host.stats().unwrap();
        let cancel = Arc::new(AtomicBool::new(true));
        worker.set_cancellation(cancel.clone());
        let path = fixture.root.join("consumer.lua");
        let position = Position {
            line: 2,
            character: 17,
        };
        let request = EditorFixture {
            path,
            source: SOURCE.into(),
            position,
        };
        assert_eq!(
            request
                .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None)
                .unwrap_err(),
            REQUEST_CANCELLED
        );
        cancel.store(false, Ordering::Release);
        fixture.hover(&mut worker, SOURCE, json!([]));
        assert_eq!(
            before["saved_database_opens"],
            model.host.stats().unwrap()["saved_database_opens"]
        );
        assert_eq!(rebuild_report(&worker)["modules_executed"], 0);
    }

    #[test]
    fn reuses_transport_and_module_functions_without_rebuilding_model() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        worker.prepare(&fixture.root, None);
        worker.runtime.as_ref().unwrap().wait(|| false).unwrap();
        let request = fixture.model_hover();
        let result = request
            .clone()
            .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None)
            .unwrap();
        assert!(result["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("String"));
        // Cached module implementations remain available in the worker VM.
        assert_eq!(fixture.builds(), 1);
        worker.prepare(&fixture.root, None);
        assert!(worker.process.is_none());
        let repeated = request
            .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None)
            .unwrap();
        assert_eq!(result["contents"], repeated["contents"]);
        assert!(worker.process.is_none());
        assert_eq!(fixture.builds(), 1);
    }

    #[test]
    fn consumer_edits_and_unrelated_lua_changes_do_not_rebuild_the_saved_model() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        fs::write(fixture.root.join("unused.lua"), "return 1").unwrap();
        fixture.hover(&mut worker, SOURCE, json!([]));
        assert_eq!(fixture.builds(), 1);
        fs::write(fixture.root.join("unused.lua"), "return 2").unwrap();
        fixture.hover(&mut worker, SOURCE, json!([]));
        assert_eq!(fixture.builds(), 1);
        let changed = SOURCE.replace("local result = value", "local another = value");
        fixture.hover(&mut worker, &changed, json!([]));
        assert_eq!(fixture.builds(), 1);
        let sessions = worker.runtime.as_ref().unwrap().host.stats().unwrap()["sessions"].clone();
        let changed = SOURCE.replace("local result = value", "local yet_another = value");
        fixture.hover(&mut worker, &changed, json!([]));
        assert_eq!(fixture.builds(), 1);
        assert_eq!(
            worker.runtime.as_ref().unwrap().host.stats().unwrap()["sessions"],
            sessions
        );
    }
    #[test]
    fn modules_loaded_before_the_model_keep_their_dependency_in_the_registry() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        let source = format!("local preload=require('external');{SOURCE}");
        assert!(
            fixture.hover(&mut worker, &source, json!([]))["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("String")
        );
        fs::write(fixture.root.join("external.lua"), "return 'Number'").unwrap();
        publish_saved_change(&worker, &fixture.root.join("external.lua")).unwrap();
        assert!(
            fixture.hover(&mut worker, &source, json!([]))["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("Number")
        );
        assert_eq!(worker.runtime.as_ref().unwrap().builds(), 2);
        assert_eq!(fixture.builds(), 2); // The client adopts the newly committed common model.
    }
    #[test]
    fn cached_hover_rejects_a_lock_changed_without_the_manifest() {
        let fixture = Fixture::new();
        fs::write(
            fixture.root.join("typeql.json"),
            json!({
                "entrypoint":"sample.project", "sdk": {
                    "source":"https://example.test/typeql", "version":"0.3.0",
                    "revision":"0123456789abcdef0123456789abcdef01234567"
                }
            })
            .to_string(),
        )
        .unwrap();
        let workspace = crate::workspace::Workspace::load(&fixture.root).unwrap();
        workspace.lock(false).unwrap();
        let mut worker = Worker::default();
        let original = fixture.hover(&mut worker, SOURCE, json!([]));
        fs::write(fixture.root.join("typeql.lock"), "{}").unwrap();
        let position = Position {
            line: 2,
            character: 17,
        };
        let request = EditorFixture {
            path: PathBuf::from("/tmp/consumer.lua"),
            source: SOURCE.into(),
            position,
        };
        let error = request
            .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None)
            .unwrap_err();
        assert!(error.contains("typeql.lock does not match"), "{error}");
        assert_eq!(fixture.builds(), 1);
        workspace.lock(false).unwrap();
        let restored = fixture.hover(&mut worker, SOURCE, json!([]));
        assert_eq!(original["contents"], restored["contents"]);
    }
    #[test]
    fn reuses_project_and_invalidates_disk_dependencies_even_at_the_same_length() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        for _ in 0..3 {
            let result = fixture.hover(&mut worker, SOURCE, json!([]));
            assert!(result["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("String"));
        }
        assert_eq!(fixture.builds(), 1);
        // external.lua lies outside lua/, and both file versions have the same
        // length: invalidation must follow dependencies and file contents.
        fs::write(fixture.root.join("external.lua"), "return 'Number'").unwrap();
        publish_saved_change(&worker, &fixture.root.join("external.lua")).unwrap();
        let result = fixture.hover(&mut worker, SOURCE, json!([]));
        assert!(result["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("Number"));
        assert_eq!(worker.runtime.as_ref().unwrap().builds(), 2);
        assert_eq!(fixture.builds(), 2);
    }

    #[test]
    fn saved_user_byte_reads_invalidate_after_function_metadata_scans() {
        let fixture = Fixture::new();
        let path = fixture.root.join("lua/sample/project.lua");
        let source = fs::read_to_string(&path).unwrap().replace(
            "local field_type = require(\"external\")",
            "local f=assert(io.open('external.lua','r'));local field_type=f:read('*a'):match(\"'(%w+)'\");f:close()",
        );
        fs::write(&path, source).unwrap();
        let mut worker = Worker::default();
        let first = fixture.hover(&mut worker, SOURCE, json!([]));
        assert!(first["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("String"));
        let before = fixture.builds();
        fs::write(fixture.root.join("external.lua"), "return 'Number'").unwrap();
        publish_saved_change(&worker, &fixture.root.join("external.lua")).unwrap();
        let second = fixture.hover(&mut worker, SOURCE, json!([]));
        assert!(second["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("Number"));
        assert_eq!(fixture.builds(), before + 1);
    }

    #[test]
    fn opening_and_closing_saved_builders_preserves_the_graph() {
        for directory in ["lua/sample", "sample"] {
            let fixture = Fixture::new();
            if directory == "sample" {
                fs::rename(fixture.root.join("lua/sample"), fixture.root.join("sample")).unwrap();
            }
            let mut worker = Worker::default();
            fixture.hover(&mut worker, SOURCE, json!([]));
            assert_eq!(fixture.builds(), 1);

            let path = fixture.root.join(directory).join("project.lua");
            let source = fs::read_to_string(&path).unwrap();
            let offset = source.find("ns.Model.field").unwrap() + "ns.Model.".len();
            let prefix = &source[..offset];
            let position = Position {
                line: prefix.bytes().filter(|byte| *byte == b'\n').count(),
                character: prefix.rsplit('\n').next().unwrap().len(),
            };
            let result = EditorFixture {
                path: path.clone(),
                source: source.to_owned(),
                position,
            }
            .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None)
            .unwrap();
            assert!(result["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("String"));
            assert_eq!(fixture.builds(), 1);

            fixture.hover(&mut worker, SOURCE, json!([]));
            assert_eq!(fixture.builds(), 1);
        }
    }

    #[test]
    fn a_saved_constructor_binding_is_read_without_executing_modules() {
        let fixture = Fixture::new();
        let path = fixture.root.join("lua/sample/project.lua");
        let source = fs::read_to_string(&path).unwrap();
        let mut worker = Worker::default();
        worker
            .saved_runtime(&fixture.root)
            .and_then(|runtime| runtime.rebuild(|| worker.cancelled()))
            .unwrap();
        let prefix = &source[..source.find("ns.Model.field").unwrap() + "ns.Model.".len()];
        let position = Position {
            line: prefix.bytes().filter(|b| *b == b'\n').count(),
            character: prefix.rsplit('\n').next().unwrap().len(),
        };
        let result = EditorFixture {
            path,
            source,
            position,
        }
        .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None)
        .unwrap();
        assert!(result.get("contents").is_some(), "{result}");
        assert_eq!(rebuild_report(&worker)["modules_executed"], 0);
    }

    fn generated_change_propagation(
        modules: usize,
        current_response_limit: Option<Duration>,
    ) -> (Duration, Value) {
        let fixture = Fixture::new();
        let mut factory = String::from("local tq=require('typeql')\nlocal modules={\n");
        for module in 0..modules {
            factory.push_str(&format!("require('sample.m{module}'),\n"));
        }
        factory.push_str("}\nreturn true\n");
        for module in 0..modules {
            let mut source=format!("local tq=require('typeql')\nlocal helper=tq.String\nlocal ns=tq.namespace('m{module}');ns.Model=tq.dimension(tq.Number);tq.use(ns)\n");
            for field in 0..100 {
                let kind = if field < 2 { "helper" } else { "tq.String" };
                source.push_str(&format!(
                    "ns.Model.with_namespace(ns):declare('field{field}',{kind})\n"
                ));
            }
            source.push_str("local field99=ns.Model.field99 -- hover99\nreturn true\n");
            fs::write(
                fixture.root.join(format!("lua/sample/m{module}.lua")),
                source,
            )
            .unwrap();
        }
        fs::write(fixture.root.join("lua/sample/project.lua"), factory).unwrap();
        let module = format!("lua/sample/m{}.lua", modules - 1);
        let mut worker = Worker::default();
        let initial = fixture.hover_at(&mut worker, &module, "field99 -- hover99");
        assert!(
            initial["contents"]["value"]
                .as_str()
                .is_some_and(|s| s.contains("String")),
            "{initial}"
        );
        let path = fixture
            .root
            .join(format!("lua/sample/m{}.lua", modules - 1));
        let original = fs::read_to_string(&path).unwrap();
        let edited = original.replace("declare('field99',tq.String)", "declare('field99',tq.Bool)");
        fs::write(&path, &edited).unwrap();
        worker.runtime.as_ref().unwrap().did_save(&path);
        let started = Instant::now();
        let updated = fixture.hover_at(&mut worker, &module, "field99 -- hover99");
        let elapsed = started.elapsed();
        assert!(
            updated["contents"]["value"]
                .as_str()
                .is_some_and(|s| s.contains("Bool") || s.contains("true")),
            "{updated}"
        );
        let report = rebuild_report(&worker);
        assert!(report["new_cells"].as_u64().unwrap() > 0, "{report}");
        if let Some(limit) = current_response_limit {
            assert!(elapsed <= limit, "{elapsed:?} exceeds {limit:?}");
        }
        (elapsed, report)
    }
    #[test]
    fn change_propagation_one_module() {
        generated_change_propagation(1, None);
    }

    #[test]
    #[ignore = "step 7: isolated release 20k budget acceptance"]
    fn change_propagation_full_twenty_thousand_declarations() {
        generated_change_propagation(200, Some(Duration::from_secs(1)));
    }

    #[test]
    fn editing_a_required_module_refreshes_declarations() {
        let fixture = Fixture::new();
        let model = "local tq=require('typeql')\nlocal ns=tq.namespace('first');ns.Model=tq.dimension(tq.Number)\nns.Model.with_namespace(ns):declare('field',tq.String)\ntq.use(ns)\nlocal field=ns.Model.field\nreturn ns.Model\n";
        let path = fixture.root.join("lua/sample/first.lua");
        fs::write(&path, model).unwrap();
        fs::write(
            fixture.root.join("lua/sample/project.lua"),
            "require('sample.first');return true\n",
        )
        .unwrap();
        let mut worker = Worker::default();
        let first = fixture.hover_at(&mut worker, "lua/sample/first.lua", "field\nreturn");
        assert!(
            first["contents"]["value"]
                .as_str()
                .unwrap_or("")
                .contains("String"),
            "{first}"
        );
        let edited = model.replace("tq.String", "tq.Bool");
        let documents = std::collections::HashMap::from([(
            file_uri(&path),
            crate::requests::Document {
                text: edited.clone(),
                version: Some(1),
                probe_offsets: syntax::probe_offsets(&edited).unwrap(),
            },
        )]);
        save_and_rebuild(&mut worker, &fixture.root, &documents).unwrap();
        assert_eq!(rebuild_report(&worker)["modules_executed"], 1);
        let result = fixture.hover_at(&mut worker, "lua/sample/first.lua", "field\nreturn");
        assert!(
            result["contents"]["value"]
                .as_str()
                .unwrap_or("")
                .contains("true"),
            "{result}"
        );
        let trivia = format!("-- moved declaration\n{edited}");
        for (version, text) in [
            (2, trivia.clone()),
            (3, trivia.replace("tq.Bool", "tq['Bool']")),
        ] {
            let documents = std::collections::HashMap::from([(
                file_uri(&path),
                crate::requests::Document {
                    probe_offsets: syntax::probe_offsets(&text).unwrap(),
                    text,
                    version: Some(version),
                },
            )]);
            save_and_rebuild(&mut worker, &fixture.root, &documents).unwrap();
            let report = rebuild_report(&worker);
            if version == 2 {
                assert_eq!(report["new_cells"], 0, "{report}");
            }
            assert_eq!(
                report["modules_executed"].as_u64().unwrap_or(0),
                if version == 2 { 0 } else { 1 },
                "{:?}",
                worker.wave
            );
        }
    }

    fn changed_constructor_outputs() -> (Fixture, Worker) {
        let fixture = Fixture::new();
        let first_path = fixture.root.join("lua/sample/first.lua");
        let first = "local tq=require('typeql')\nreturn function() local ns=tq.namespace('first');ns.Row=tq.dimension(tq.String);local Row=ns.Row.with_namespace(ns);Row:declare('raw',tq.String);Row.field=Row.raw;return Row.field end\n";
        fs::write(&first_path, first).unwrap();
        fs::write(fixture.root.join("lua/sample/second.lua"), "local tq=require('typeql')\nreturn function() local ns=tq.namespace('second');ns.Row=tq.dimension(tq.String);local Row=ns.Row.with_namespace(ns);Row:declare('raw',tq.String);Row.field=Row.raw;return Row.field end\n").unwrap();
        fs::write(fixture.root.join("lua/sample/project.lua"), "local first=require('sample.first');local second=require('sample.second');first();second();return true\n").unwrap();
        let mut worker = Worker::default();
        let initial = fixture.hover_at(&mut worker, "lua/sample/first.lua", ".field=Row.raw");
        assert!(
            initial["contents"]["value"]
                .as_str()
                .unwrap_or("")
                .contains("String"),
            "{initial}"
        );
        let edited = first.replace("declare('raw',tq.String)", "declare('raw',tq.Bool)");
        let documents = std::collections::HashMap::from([(
            file_uri(&first_path),
            crate::requests::Document {
                text: edited.clone(),
                version: Some(1),
                probe_offsets: syntax::probe_offsets(&edited).unwrap(),
            },
        )]);
        save_and_rebuild(&mut worker, &fixture.root, &documents).unwrap();
        (fixture, worker)
    }

    #[test]
    fn unchanged_module_constructors_reuse_saved_cell_outputs() {
        let (fixture, mut worker) = changed_constructor_outputs();
        let hover = fixture.hover_at(&mut worker, "lua/sample/first.lua", ".field=Row.raw");
        assert!(
            hover["contents"]["value"]
                .as_str()
                .unwrap_or("")
                .contains("false | true"),
            "{hover}"
        );
    }

    #[test]
    fn a_failed_generation_is_not_retained_after_the_dependency_is_repaired() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        fixture.hover(&mut worker, SOURCE, json!([]));
        let external = fixture.root.join("external.lua");
        fs::write(&external, "error('broken dependency')").unwrap();
        publish_saved_change(&worker, &external).unwrap();
        assert!(
            !worker.runtime.as_ref().unwrap().rebuild(|| false).unwrap()["errors"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        fs::write(&external, "return 'Number'").unwrap();
        publish_saved_change(&worker, &external).unwrap();
        let repaired = fixture.hover(&mut worker, SOURCE, json!([]));
        assert!(
            repaired["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("Number"),
            "{repaired}"
        );
    }
    #[test]
    fn explorer_keeps_sources_when_parent_pwd_is_another_workspace() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        let path = fixture.root.join("lua/sample/project.lua");
        let report = worker
            .saved_runtime(&fixture.root)
            .and_then(|runtime| runtime.rebuild(|| worker.cancelled()))
            .unwrap();
        let host = &worker.runtime.as_ref().unwrap().host;
        let names = host.published().unwrap().names().unwrap();
        let entry = names
            .iter()
            .find(|(namespace, name, _)| namespace == "fixture" && name == "Model")
            .unwrap_or_else(|| panic!("missing saved Name: {report}"));
        let saved = json!({"namespace":"fixture","name":"Model","cell":entry.2.cell.0});
        let request = json!({"method":"open","selector":{"saved":saved}});
        let opened = crate::requests::evaluate_explorer(
            &mut worker,
            &fixture.root,
            &json!({"args":["--explorer",request.to_string()]}),
        )
        .unwrap();
        let document = &opened["document"];
        assert_eq!(document["saved"], saved);
        let relative = document["definition"]["path"].as_str().unwrap();
        assert_eq!(fixture.root.join(relative), path, "{document}");
        assert_eq!(document["definition"]["line"], 7, "{document}");
    }
}
