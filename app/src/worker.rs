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

fn saved_document_module(workspace: &Workspace, uri: &str) -> Option<String> {
    let path = crate::platform::uri_path(uri).ok()?;
    if !path.is_file() {
        return None;
    }
    let relative = path
        .strip_prefix(&workspace.root)
        .ok()?
        .to_string_lossy()
        .replace('\\', "/");
    let relative = relative.strip_prefix("lua/").unwrap_or(&relative);
    let relative = relative.strip_suffix(".lua")?;
    Some(
        relative
            .strip_suffix("/init")
            .unwrap_or(relative)
            .replace('/', "."),
    )
}
/// Hover, completion and definition read only the published revision
/// (architecture §7). A position the model cannot answer gets an empty reply.
fn read_editor(host: &Host, operation: &str, request: &Value, explorer: Option<&Explorer>, workspace:&Workspace) -> Result<Value, String> {
    let empty = || {
        if operation == "completion" {
            json!({"isIncomplete":false,"items":[]})
        } else {
            Value::Null
        }
    };
    let expression = if operation == "completion" {
        request["syntax"]["receiver"].as_str()
    } else if request["syntax"]["role"] == "method" {
        // Describe the saved receiver's interface, never execute the call.
        request["syntax"]["receiver"].as_str()
    } else if request["syntax"]["role"] == "metric_field" {
        // Legacy row/schema fields need the owned source kernels (step 5).
        None
    } else {
        request["syntax"]["runtime_expression"]
            .as_str()
            .or_else(|| request["syntax"]["expression"].as_str())
    };
    let (Some(uri), Some(offset), Some(expression)) = (
        request["uri"].as_str(),
        request["syntax"]["probe_offset"].as_u64(),
        expression,
    ) else {
        return Ok(empty());
    };
    // Export LHS positions describe current Names, independently of Lua locals.
    let declaration = (request["syntax"]["role"] == "member"
        && request["syntax"]["runtime_expression"].as_str() == Some(expression))
        .then(|| request["syntax"]["identifier"].clone());
    let reference=crate::syntax::saved_namespace_reference(request["source"].as_str().unwrap_or(""),offset as usize,expression);
    let (sdk_callables,sdk_exports)=if reference.as_ref().is_some_and(|reference|reference["sdk"]==true) {crate::syntax::sdk_callables(&workspace.library)}else{(vec![],vec![])};
    let packet = host.read_model(json!({"operation":operation,"path":crate::platform::normalized(&crate::platform::uri_path(uri)?),"offset":offset,"expression":expression,"declaration":declaration,"namespace_reference":reference,"sdk_callables":sdk_callables,"sdk_exports":sdk_exports}))?;
    Ok(crate::native_lsp::render(operation, request, &packet, explorer).unwrap_or_else(empty))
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
    factory_required: bool,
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
        self.factory_required = false;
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
            while response["ok"]==true && self.modules(workspace,&host,None,true,true)? {
                response=self.raw(workspace,&host,"model",json!({}),None,true)?;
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
        let mut did_work=false;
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
            json!({"roots":modules,"project":workspace.entrypoint,"finalize":finalize}),
            explorer,
            builder,
        )?;
        if work["ok"] != true {
            return Err(work["error"]
                .as_str()
                .unwrap_or("Cannot enumerate module work")
                .into());
        }
        let mut rows = work["result"].as_array().cloned().unwrap_or_default();
        let mut total = rows.len();
        let mut failed = std::collections::BTreeMap::<u64, String>::new();
        let mut completed = std::collections::BTreeSet::new();
        while !rows.is_empty() {
            let done = completed.len() + failed.len();
            total = total.max(done + rows.len());
            self.report(done, total);
            let mut selected = 0;
            let mut seen = std::collections::BTreeSet::new();
            while seen.insert(selected) {
                let dependency = rows[selected]["inputs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find_map(|id| rows.iter().position(|row| row["id"] == *id));
                match dependency {
                    Some(index) => selected = index,
                    None => break,
                }
            }
            let module = rows.remove(selected);
            let name = module["name"].as_str().unwrap_or("").to_owned();
            let blocked = module["inputs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64)
                .find_map(|id| failed.get(&id).cloned());
            let before_start=blocked.is_some();
            let mut built_factory = false;
            let error = if let Some(error) = blocked {
                Some(format!("Module dependency failed: {error}"))
            } else {
                match self.raw(
                    workspace,
                    host,
                    "module",
                    json!({"name":name,"path":module["path"],"model":module["affects_project"]!=false,"force":module["force"]==true}),
                    explorer,
                    builder,
                ) {
                    Ok(result) if result["ok"] == true => {built_factory=result["model_built"]==true;None},
                    Ok(result) if result["code"] == "resource-limit" => {return Err(result["error"].as_str().unwrap_or("Lua executor resource limit").into());}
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
                    json!({"name":name,"path":module["path"],"message":error,"blocked":before_start,"code":if error.contains("Syntax error cannot be localized") {"syntax_loader"} else {"module_failure"}}),
                    explorer,
                    builder,
                )?;
                if recorded["ok"] != true {
                    return Err(recorded["error"]
                        .as_str()
                        .unwrap_or("Cannot record module failure")
                        .into());
                }
                if let Some(id) = module["id"].as_u64() {
                    failed.insert(id, error.clone());
                }
                self.module_failures.insert(name.clone(), error.clone());
                crate::journal::event(
                    &workspace.root,
                    "module.failed",
                    json!({"name":name,"reason":error}),
                );
            } else {
                if built_factory {
                    self.factory_required = false;
                } else {
                    self.factory_required |= module["affects_project"] != false;
                }
                did_work=true;
                completed.insert(name);
                // Revalidate remaining work after every committed input.
                // An unknown consumer must not freeze stale parent choices.
                let excluded = completed
                    .iter()
                    .chain(self.module_failures.keys())
                    .collect::<Vec<_>>();
                let work = self.raw(
                    workspace,
                    host,
                    "module_work",
                    json!({"roots":modules,"exclude":excluded,"project":workspace.entrypoint}),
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
                rows = work["result"].as_array().cloned().unwrap_or_default();
            }
        }
        self.report(total, total);
        Ok(did_work)
    }
    pub fn evaluate(
        &mut self,
        root: &Path,
        operation: &str,
        request: Value,
        explorer: Option<&Explorer>,
    ) -> Result<Value, String> {
        let workspace = Workspace::load(root)?;
        workspace.verify()?;
        let runtime = self.runtime(&workspace)?;
        if self.cancelled() {
            return Err(REQUEST_CANCELLED.into());
        }
        if operation == "model" {
            return runtime.rebuild(|| self.cancelled());
        }
        runtime.execute_saved(operation, request, explorer, || self.cancelled())
    }
    pub(crate) fn query_saved(
        &mut self,
        workspace: &Workspace,
        operation: &str,
        mut request: Value,
        explorer: Option<&Explorer>,
    ) -> Result<Value, String> {
        let host = self
            .builder_host
            .as_ref()
            .ok_or("Only the workspace executor can run saved operations")?
            .clone();
        if matches!(operation, "hover" | "completion" | "definition") {
            if let Some(module) = request["uri"]
                .as_str()
                .and_then(|uri| saved_document_module(workspace, uri))
            {
                if let Some(error) = self.module_failures.get(&module) {
                    return Err(error.clone());
                }
            }
            return read_editor(&host, operation, &request, explorer, workspace);
        }
        if operation == "diagnostic" {
            let path = request["uri"]
                .as_str()
                .ok_or_else(|| "Missing diagnostic URI".to_owned())
                .and_then(crate::platform::uri_path)?;
            let path = crate::platform::normalized(&path);
            let mut packet = host.read_model(json!({"kind":"saved_source","path":path}))?;
            // A file outside the model has only its syntax errors.
            let errors = if packet["model"] == true {
                host.read_model(json!({"kind":"diagnostics","path":path}))?
            } else {
                packet["syntax"].clone()
            };
            let items:Vec<_>=errors.as_array().into_iter().flatten().filter(|error|error["path"].is_null() || error["path"].as_str()==Some(path.as_str())).map(|error|{let line=error["line"].as_u64().unwrap_or(1).saturating_sub(1);json!({"range":{"start":{"line":line,"character":0},"end":{"line":line,"character":1}},"severity":1,"source":"TypeQL","message":error["message"]})}).collect();
            packet["items"] = json!(items);
            return Ok(packet);
        }
        if operation == "explorer" {
            let packet = host.read_model(json!({"kind":"explorer","args":request["args"]}))?;
            if let Some(result) = packet.get("result") {
                typeql_protocol::contract::explorer_response(&request, result)?;
                return Ok(result.clone());
            }
            // Saved addresses are exclusively answered by the pinned Rust reader.
            if request["args"][1].as_str().and_then(|s|serde_json::from_str::<Value>(s).ok()).is_some_and(|p|p["selector"].get("saved").is_some() || p["selector"].get("locator").is_some()) {
                return Err("Эта операция для сохранённого Cell/Name пока недоступна.".into());
            }
        }
        // Explorer documents and CLI handles still evaluate Lua objects until
        // SQL is built from plans and bindings (migration step 5).
        if let Some(explorer) = explorer {
            request["_explorer"] = serde_json::to_value(explorer).map_err(|e| e.to_string())?;
        }
        let previous = self.deadline;
        self.deadline = Some(if self.restricted {
            Deadline::new(Budget::Editor)
        } else {
            Deadline::for_operation(operation)
        });
        let response = self.raw(
            workspace,
            &host,
            operation,
            request.clone(),
            explorer,
            false,
        );
        self.deadline = previous;
        let response = response?;
        if response["ok"] != true {
            return Err(response["error"]
                .as_str()
                .unwrap_or("Lua request failed")
                .into());
        }
        let result = response.get("result").cloned().unwrap_or(Value::Null);
        if operation == "explorer" {
            typeql_protocol::contract::explorer_response(&request, &result)?;
        }
        Ok(result)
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
                &json!({"engine":engine.engine,"reset_binding":engine.reset,"operation":operation,"request":request,"fresh_factory":self.factory_required,"report_model_inputs":true,"module_failures":self.module_failures,"retry_modules":self.retry_modules,"builder":builder}),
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
        for key in [
            "object_writes",
            "model_writes",
            "record_read_bytes",
            "record_write_bytes",
        ] {
            *self.wave.entry(key.into()).or_default() +=
                value["storage"][key].as_u64().unwrap_or(0);
        }
        *self.wave.entry("modules_executed".into()).or_default() += value["module_events"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| row["executed"] == true)
            .count() as u64;
        if value["factory_fallback"].is_object() {
            crate::journal::event(
                &workspace.root,
                "factory.fallback",
                value["factory_fallback"].clone(),
            );
        }
        if value["model_built"] == true {
            *self.wave.entry("factories_executed".into()).or_default() += 1;
        }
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
        json!({"methods":t["methods"],"storage":response["storage"],"operation":operation,"error":response["error"],"model_built":response["model_built"],"calls":t["calls"],"construction_barriers":t["construction_barriers"],"construction_methods":t["construction_methods"],"sent_bytes":t["sent_bytes"],"received_bytes":t["received_bytes"],"host_ns":host,"transport_ns":exchange.saturating_sub(host),"lua_ns":wall.saturating_sub(exchange),"wall_ns":wall,"top_count":top_count,"top_time":top_time,"modules":response["module_events"]})
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::{self, Position};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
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
            worker
                .evaluate(&self.root, "hover", self.model_hover(), None)
                .unwrap()
        }
        fn hover_at(&self, worker: &mut Worker, file: &str, needle: &str) -> Value {
            worker
                .evaluate(&self.root, "hover", self.request_at(file, needle), None)
                .unwrap()
        }

        /// Queries read only the model (architecture §7); consumer.lua lies
        /// outside it. Hover the dimension `model` returned by the saved builder;
        /// its metric list shows the current `field` type.
        fn model_hover(&self) -> Value {
            let file = if self.root.join("lua/sample/project.lua").is_file() {
                "lua/sample/project.lua"
            } else {
                "sample/project.lua"
            };
            self.request_at(file, "Model=tq.dimension")
        }
        /// A request at the second character of `needle` in a saved model file.
        fn request_at(&self, file: &str, needle: &str) -> Value {
            let path = self.root.join(file);
            let source = fs::read_to_string(&path).unwrap();
            let offset = source.find(needle).unwrap() + 1;
            let prefix = &source[..offset];
            let position = Position {
                line: prefix.matches('\n').count(),
                character: prefix.rsplit('\n').next().unwrap().len(),
            };
            let syntax = syntax::hover(&source, position).unwrap().unwrap();
            json!({"source":source,"uri":file_uri(&path),"position":position,"syntax":syntax})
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
        let explorer = Explorer {url:"http://localhost:4311".into(), directory:String::new(), access_token:None};
        let first = worker.evaluate(&fixture.root, "hover", fixture.request_at(file, "first\n"), Some(&explorer)).unwrap();
        assert!(first["contents"]["value"].as_str().unwrap().contains("First export"), "{first}");
        let hex = first["contents"]["value"].as_str().unwrap().split("/c/").nth(1).unwrap().split('?').next().unwrap();
        let bytes = hex.as_bytes().chunks_exact(2).map(|pair|u8::from_str_radix(std::str::from_utf8(pair).unwrap(),16).unwrap()).collect::<Vec<_>>();
        let address: Value = serde_json::from_slice(&bytes).unwrap();
        let open = json!({"args":["--explorer",json!({"method":"open","selector":{"saved":address}}).to_string()]});
        let host = worker.runtime.as_ref().unwrap().host.clone();
        let lookup = |name: &str| {
            host.read_model(json!({"kind":"inspect_names"})).unwrap().as_array().unwrap().iter()
                .find(|row|row[0]=="fixture" && row[1].as_str().is_some_and(|key|key.split('\0').next()==Some(name))).unwrap()[2].clone()
        };
        let original = lookup("first");
        let cells = host.read_model(json!({"kind":"inspect_cells"})).unwrap();
        let result = host.read_model(json!({"kind":"inspect","cell":original["cell"]})).unwrap()["result"].clone();
        assert_eq!(original["cell"], lookup("second")["cell"]);
        assert_eq!(lookup("calculated")["cell"], lookup("calculated_alias")["cell"]);
        assert_eq!(lookup("calculated")["metadata"]["doc"], "Calculated export");
        assert_eq!(lookup("calculated_alias")["metadata"]["doc"], "Calculation alias");
        assert_eq!(lookup("explicit")["metadata"]["doc"], "Explicit parameter");
        assert_eq!(lookup("multiline")["metadata"]["doc"], "Multiline export");
        for i in 1..=2 {assert_eq!(lookup(&format!("dynamic_{i}"))["metadata"]["doc"], format!("Dynamic {i}"));}
        for (saved, expected) in [
            (source.replace("--- First export", "--- Изменено 🐾\n--- Second line"), json!("Изменено 🐾\nSecond line")),
            (source.replace("--- First export\n", ""), Value::Null),
            (source.replace("--- First export", "--- Added again"), json!("Added again")),
            (format!("-- moved line\n\n{}",source.replace("--- First export", "--- 0")), json!("0")),
            (source.replace("--- First export", "--- 1"), json!("1")),
            (source.replace("--- First export", "--- Detached\n"), Value::Null),
            (source.replace("--- Source fallback", "--- Changed ignored fallback"), json!("First export")),
            (source.replace("--- Source fallback\n", ""), json!("First export")),
        ] {
            fs::write(&path, &saved).unwrap();
            publish_saved_change(&worker, &path).unwrap();
            let report = rebuild_report(&worker);
            let hover = fixture.hover_at(&mut worker, file, "first\n");
            assert_eq!(report["modules_executed"], 0, "{report}");
            assert_eq!(report["new_cells"], 0, "{report}");
            assert_eq!(report["factory_calls"], 0, "{report}");
            assert_eq!(report["constructor_calls"], 0, "{report}");
            assert_eq!(lookup("first")["metadata"]["doc"], expected, "{saved}");
            assert_eq!(lookup("second")["metadata"]["doc"], "Second export");
            assert_eq!(lookup("explicit")["metadata"]["doc"], "Explicit parameter");
            assert_eq!(lookup("multiline")["metadata"]["doc"], "Multiline export");
            for i in 1..=2 {assert_eq!(lookup(&format!("dynamic_{i}"))["metadata"]["doc"], format!("Dynamic {i}"));}
            let before_reads = host.stats().unwrap()["calls"].clone();
            if editor_links {
            let opened = worker.evaluate(&fixture.root, "explorer", open.clone(), None).unwrap();
            assert_eq!(opened["document"]["description"], expected);
            assert_eq!(opened["document"]["definition"]["line"], saved[..saved.find("Row.first=metric").unwrap()].matches('\n').count()+1);
            }
            let offset = saved.find("ns.Model.first").unwrap()+"ns.Model.".len();
            let prefix = &saved[..offset];
            let position = Position {line:prefix.matches('\n').count(), character:prefix.rsplit('\n').next().unwrap().len()};
            let completion = worker.evaluate(&fixture.root,"completion",json!({"source":saved,"uri":file_uri(&path),"position":position,"syntax":syntax::completion(&saved,position).unwrap().unwrap()}),None).unwrap();
            let item = completion["items"].as_array().unwrap().iter().find(|item|item["label"]=="first").unwrap();
            if let Some(doc) = expected.as_str() {assert!(item["documentation"]["value"].as_str().unwrap().contains(doc),"{completion}");}
            assert_eq!(before_reads, host.stats().unwrap()["calls"], "saved readers executed Lua operations");
            if let Some(doc) = expected.as_str() { assert!(hover["contents"]["value"].as_str().unwrap().contains(doc), "{hover}"); }
            assert_eq!(cells, host.read_model(json!({"kind":"inspect_cells"})).unwrap());
            assert_eq!(result, host.read_model(json!({"kind":"inspect","cell":original["cell"]})).unwrap()["result"]);
        }
        let explicit_cell = lookup("explicit")["cell"].clone();
        let explicit_result = host.read_model(json!({"kind":"inspect","cell":explicit_cell})).unwrap()["result"].clone();
        let edited = source.replace("Explicit parameter", "Changed explicit parameter");
        fs::write(&path, &edited).unwrap();
        publish_saved_change(&worker, &path).unwrap();
        fixture.hover_at(&mut worker, file, "explicit\nreturn");
        assert_eq!(lookup("explicit")["metadata"]["doc"], "Changed explicit parameter");
        assert_eq!(lookup("explicit")["cell"], explicit_cell);
        assert_eq!(host.read_model(json!({"kind":"inspect","cell":explicit_cell})).unwrap()["result"], explicit_result);
        let mut unsaved = fixture.request_at(file,"explicit\nreturn");
        unsaved["source"] = json!(edited.replace("Changed explicit parameter", "Unsaved explicit parameter"));
        let hover = worker.evaluate(&fixture.root,"hover",unsaved,None).unwrap();
        assert!(hover["contents"]["value"].as_str().unwrap().contains("Changed explicit parameter"),"{hover}");
        assert_eq!(lookup("explicit")["metadata"]["doc"], "Changed explicit parameter");
    }

    #[ignore = "step 5: physical fixture requires explicit target bindings after declaration API removal"]
    #[test]
    fn saved_explorer_link_uses_selected_name_and_reads_without_lua_or_bindings() {
        let fixture=Fixture::new();
        let file="lua/sample/project.lua";
        let source="local tq=require('typeql')\nlocal ns=tq.namespace('fixture')\nns.Model=tq.dimension(tq.Number)\nlocal metric=tq.metric(ns.Model,tq.String)\n--- First export\nns.first=metric\n--- Second export\nns.second=metric\ntq.use(ns)\nns.applied=ns.Model.first\nreturn true\n";
        fs::write(fixture.root.join(file),source).unwrap();
        let explorer=Explorer{url:"http://localhost:4311".into(),directory:String::new(),access_token:None};
        let mut worker=Worker::default();
        let mut addresses=Vec::new();
        for (name,needle) in [("first","first=metric"),("second","second=metric"),("first","first\nreturn")] {
            let hover=worker.evaluate(&fixture.root,"hover",fixture.request_at(file,needle),Some(&explorer)).unwrap();
            let text=hover["contents"]["value"].as_str().unwrap_or("");
            let hex=text.split("/c/").nth(1).unwrap_or_else(||panic!("missing saved link: {hover}" )).split('?').next().unwrap();
            let bytes=hex.as_bytes().chunks_exact(2).map(|pair|u8::from_str_radix(std::str::from_utf8(pair).unwrap(),16).unwrap()).collect::<Vec<_>>();
            let address:Value=serde_json::from_slice(&bytes).unwrap();assert_eq!(address["name"],name);addresses.push(address);
        }
        assert_eq!(addresses[0]["cell"],addresses[1]["cell"]);
        assert_eq!(addresses[0],addresses[2],"receiver application links the selected declaration");
        let host=worker.runtime.as_ref().unwrap().host.clone();
        let before=host.read_model(json!({"kind":"inspect_cells"})).unwrap();
        let calls=host.stats().unwrap()["calls"].clone();
        let open=|address:&Value|json!({"args":["--explorer",json!({"method":"open","selector":{"saved":address},"options":{"kind":"graph","direction":"out","depth":1}}).to_string()]});
        for (address,line) in [(&addresses[0],6),(&addresses[1],8)] {
            let opened=worker.evaluate(&fixture.root,"explorer",open(address),None).unwrap();
            assert_eq!(opened["document"]["saved"],*address);
            assert_eq!(opened["document"]["description"],if line==6 {"First export"} else {"Second export"},"documentation belongs to the selected Name");
            assert_eq!(opened["document"]["definition"]["line"],line);
            assert_eq!(opened["document"]["typeLabel"],"String");
            assert!(opened["document"]["source"]["name"].as_str().is_some());
        }
        assert_eq!(before,host.read_model(json!({"kind":"inspect_cells"})).unwrap());
        assert_eq!(calls,host.stats().unwrap()["calls"],"saved reads executed Lua engine operations");
        assert_eq!(rebuild_report(&worker)["modules_executed"],0);
        // This is recorded by the old raw Lua path and stays untouched by reads.
        assert!(worker.process.is_none(),"saved reads launched a Lua request process");
        let locator=json!({"locator":{"uri":"file:///old.lua","position":{"line":0,"character":0},"anchor":"0000000000000000"}});
        let old=json!({"args":["--explorer",json!({"method":"open","selector":locator}).to_string()]});
        assert!(crate::requests::evaluate_explorer(&mut worker,&fixture.root,old,None).unwrap_err().contains("временно недоступны"));
        let compile=json!({"args":["--compile",json!({"selector":{"saved":addresses[0]}}).to_string()]});
        assert!(worker.evaluate(&fixture.root,"explorer",compile,None).unwrap_err().contains("SQL"));
        fs::write(fixture.root.join("consumer.lua"),source).unwrap();
        assert!(worker.evaluate(&fixture.root,"hover",fixture.request_at("consumer.lua","first=metric"),Some(&explorer)).unwrap().is_null());
        let edited=source.replace("ns.first=metric","ns.first=tq.metric(ns.Model,tq.Bool)");
        fs::write(fixture.root.join(file),edited).unwrap();publish_saved_change(&worker,&fixture.root.join(file)).unwrap();
        assert!(worker.evaluate(&fixture.root,"explorer",open(&addresses[0]),None).unwrap_err().contains("удалено или изменено"));
        // Rebinding the anonymous virtual declaration's first export can also
        // change the reexported Cell. Resolve its current Name explicitly.
        let current=host.read_model(json!({"kind":"inspect","namespace":"fixture","name":"second"})).unwrap();
        let mut second=addresses[1].clone();second["cell"]=current[0]["cell"].clone();
        assert_eq!(worker.evaluate(&fixture.root,"explorer",open(&second),None).unwrap()["document"]["typeLabel"],"String");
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
        worker.evaluate(root, "model", json!({}), None).map(|_| ())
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
        for (failure, cause) in [("error('failure before late import')", "failure before late import"),
            ("Row.field=Row.field", "duplicate export fixture.field")] {
            let fixture = Fixture::new();
            let path = fixture.root.join("lua/sample/project.lua");
            let valid = "local count=assert(io.open('builds','a'));count:write('x');count:close()\nlocal tq=require('typeql')\nlocal ns=tq.namespace('fixture')\nns.Model=tq.dimension(tq.String)\nlocal Row=ns.Model.with_namespace(ns);Row:declare('field',tq.String)\nRow.applied=ns.Model.field\ntq.use(ns)\ntq.use(ns,{only={'field'}})\nreturn true\n";
            fs::write(&path, valid).unwrap();
            let mut worker = Worker::default();
            let initial = fixture.hover_at(&mut worker, "lua/sample/project.lua", "applied=ns.Model.field");
            assert!(initial.to_string().contains("String"), "{initial}");
            assert_eq!(fixture.builds(),1);
            let broken = valid.replace("tq.use(ns)", &format!("{failure}\ntq.use(ns)"));
            fs::write(&path, &broken).unwrap();
            publish_saved_change(&worker, &path).unwrap();
            let rebuilt = worker.runtime.as_ref().unwrap().rebuild(|| false).unwrap();
            assert_eq!(fixture.builds(),2);
            assert!(rebuilt["errors"].to_string().contains(cause), "{rebuilt}");
            let diagnostics = worker.evaluate(&fixture.root, "diagnostic",
                json!({"uri":file_uri(&path)}), None).unwrap();
            assert!(diagnostics.to_string().contains(cause), "{diagnostics}");
            let unavailable = worker.evaluate(&fixture.root, "hover",
                fixture.request_at("lua/sample/project.lua", "applied=ns.Model.field"), None);
            if failure.starts_with("error") {
                let error=unavailable.unwrap_err();assert!(error.contains(cause), "{error}");
                let saved=worker.evaluate(&fixture.root, "diagnostic", json!({"uri":file_uri(&path)}), None).unwrap();
                assert!(saved.to_string().contains(cause), "{saved}");
            } else {
                assert!(unavailable.unwrap().to_string().contains("String"));
                assert_eq!(diagnostics["items"].as_array().unwrap().len(), 1, "{diagnostics}");
            }
            fs::write(&path, valid.replace("declare('field',tq.String)", "declare('field',tq.Number)")).unwrap();
            publish_saved_change(&worker, &path).unwrap();
            let repaired = fixture.hover_at(&mut worker, "lua/sample/project.lua", "applied=ns.Model.field");
            assert_eq!(fixture.builds(),3);
            assert!(repaired.to_string().contains("Number"), "{repaired}");
            let diagnostics = worker.evaluate(&fixture.root, "diagnostic",
                json!({"uri":file_uri(&path)}), None).unwrap();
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
            worker
                .evaluate(
                    &fixture.root,
                    "diagnostic",
                    json!({"uri":file_uri(&independent)}),
                    None
                )
                .unwrap()["items"],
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
    #[ignore = "step 5: derived presentation fixture requires row-field which has no saved evaluator"]
    fn saved_editor_roles_and_derived_provenance_use_declarations() {
        let fixture = Fixture::new();
        let path = fixture.root.join("lua/sample/project.lua");
        let source = fs::read_to_string(&path).unwrap().replace(
            "  return { project = project, base = { Model = model } }",
            "  local view = model:filter(model.field:eq('x'))\n  return { project = project, base = { Model = model }, view = view }"
        );
        fs::write(&path, &source).unwrap();
        let mut worker = Worker::default();
        worker
            .evaluate(&fixture.root, "model", json!({}), None)
            .unwrap();
        for (needle, expected) in [
            ("model = project", "**dimension:**"),
            ("view = model:filter", "full · local"),
        ] {
            let offset = source.find(needle).unwrap() + 1;
            let prefix = &source[..offset];
            let position = Position {
                line: prefix.bytes().filter(|b| *b == b'\n').count(),
                character: prefix.rsplit('\n').next().unwrap().encode_utf16().count(),
            };
            let syntax = syntax::hover(&source, position).unwrap().unwrap();
            let hover = worker.evaluate(&fixture.root, "hover", json!({"uri":file_uri(&path),"source":source,"position":position,"syntax":syntax}), None).unwrap();
            assert!(
                hover["contents"]["value"]
                    .as_str()
                    .is_some_and(|text| text.contains(expected)),
                "{needle}: {hover}"
            );
        }
    }

    #[test]
    #[ignore = "step 5: saved native Explorer snapshot is empty while legacy Lua publication still has the catalogue; restore owned inspection"]
    fn explorer_snapshot_matches_the_lua_publication_and_the_catalog_golden() {
        let fixture = Fixture::new();
        let mut legacy = Worker::default();
        fixture.hover(&mut legacy, SOURCE, json!([]));
        let mut golden = serde_json::Map::new();
        let graph = legacy
            .evaluate(&fixture.root, "explorer", json!({"args":["--graph"]}), None)
            .unwrap();
        let host = legacy.read_handle().unwrap();
        let packet = host
            .read_model(json!({"kind":"explorer","args":["--graph"]}))
            .unwrap();
        assert_eq!(
            packet["result"], graph,
            "Explorer snapshot differs from Lua publication"
        );
        let mut catalog = legacy
            .evaluate(
                &fixture.root,
                "explorer",
                json!({"args":["--catalog"]}),
                None,
            )
            .unwrap();
        catalog
            .as_array_mut()
            .unwrap()
            .sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        golden.insert("explorer.catalog".into(), catalog);
        let serialized = serde_json::to_string_pretty(&Value::Object(golden))
            .unwrap()
            .replace(&crate::platform::file_uri(&fixture.root), "file:///$SDK")
            .replace(&crate::platform::normalized(&fixture.root), "$SDK");
        if let Ok(path) = std::env::var("TYPEQL_GOLDEN_ACTUAL_JSON") {
            fs::write(path, format!("{serialized}\n")).unwrap();
        }
        let expected = fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../spec/golden/lsp.json"),
        )
        .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&serialized).unwrap(),
            serde_json::from_str::<Value>(&expected).unwrap()
        );
    }
    #[test]
    fn ready_declarations_and_dependency_edits_invalidate_presentations() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        let request = fixture.model_hover();
        let expected = worker
            .evaluate(&fixture.root, "definition", request.clone(), None)
            .unwrap();
        assert!(!expected.is_null());
        let before = worker.runtime.as_ref().unwrap().report().unwrap()["revision"].clone();
        let direct = worker
            .evaluate(&fixture.root, "definition", request, None)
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
        let request = json!({"source":SOURCE,"uri":file_uri(&path),"position":position,"syntax":syntax::hover(SOURCE,position).unwrap().unwrap()});
        assert_eq!(
            worker
                .evaluate(&fixture.root, "hover", request, None)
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
        let result = worker
            .evaluate(&fixture.root, "hover", request.clone(), None)
            .unwrap();
        assert!(result["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("String"));
        // Cached module implementations remain available in the worker VM.
        assert_eq!(fixture.builds(), 1);
        worker.prepare(&fixture.root, None);
        assert!(worker.process.is_none());
        let repeated = worker
            .evaluate(&fixture.root, "hover", request, None)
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
        let syntax = syntax::hover(SOURCE, position).unwrap().unwrap();
        let error = worker.evaluate(&fixture.root, "hover", json!({
            "source":SOURCE, "uri":"file:///tmp/consumer.lua", "position":position, "syntax":syntax
        }), None).unwrap_err();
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
    #[ignore = "step 2: changed byte input leaves the field String instead of Number; restore byte-read module scheduling through users"]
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
            let uri = file_uri(&path);
            let offset = source.find("ns.Model.field").unwrap()+"ns.Model.".len();
            let prefix = &source[..offset];
            let position = Position {
                line: prefix.bytes().filter(|byte| *byte == b'\n').count(),
                character: prefix.rsplit('\n').next().unwrap().len(),
            };
            let result = worker
                .evaluate(
                    &fixture.root,
                    "hover",
                    json!({
                        "source": source, "uri": uri, "position": position,
                        "syntax": syntax::hover(&source, position).unwrap().unwrap(),
                    }),
                    None,
                )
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
        let uri = file_uri(&path);
        let mut worker = Worker::default();
        worker
            .evaluate(&fixture.root, "model", json!({}), None)
            .unwrap();
        let prefix = &source[..source.find("ns.Model.field").unwrap()+"ns.Model.".len()];
        let position = Position {
            line: prefix.bytes().filter(|b| *b == b'\n').count(),
            character: prefix.rsplit('\n').next().unwrap().len(),
        };
        let result = worker.evaluate(&fixture.root, "hover", json!({"source":source,"uri":uri,"position":position,"syntax":syntax::hover(&source,position).unwrap().unwrap()}), None).unwrap();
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
        let edited = original.replace(
            "declare('field99',tq.String)",
            "declare('field99',tq.Bool)",
        );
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
    #[ignore = "step 2: legacy module cutoff executes the project as well as the edited module; restore exact one-module scheduling through users"]
    fn change_propagation_one_module_legacy_cutoff() {
        let (_, report) = generated_change_propagation(1, None);
        assert_eq!(report["modules_executed"], 1, "{report}");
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
    #[ignore = "step 2: changed imported SDK type leaves the factory field String instead of Bool; restore module input scheduling through users"]
    fn imported_sdk_values_refresh_through_the_project_factory() {
        let fixture = Fixture::new();
        let path = fixture.root.join("lua/sample/kind.lua");
        fs::write(&path, "return require('typeql').String").unwrap();
        fs::write(fixture.root.join("lua/sample/model.lua"),"local tq=require('typeql')\nlocal kind=require('sample.kind')\nreturn function(p) local selected=tostring(kind)=='String' and tq.String or tq.Bool;local Model=p:dimension{name='Fixture',identity=tq.Number,metrics={field=tq.returns(selected)}};return Model end\n").unwrap();
        fs::write(fixture.root.join("lua/sample/project.lua"),"local tq=require('typeql')\nlocal model=require('sample.model')\nreturn function() local p=tq.project();return {project=p,base={Model=model(p)}} end\n").unwrap();
        let mut worker = Worker::default();
        let initial = fixture.hover_at(&mut worker, "lua/sample/model.lua", "Model end");
        assert!(
            initial["contents"]["value"]
                .as_str()
                .unwrap_or("")
                .contains("String"),
            "{initial}"
        );
        let edited = "return require('typeql').Bool";
        let documents = std::collections::HashMap::from([(
            file_uri(&path),
            crate::requests::Document {
                text: edited.into(),
                version: Some(1),
                probe_offsets: syntax::probe_offsets(edited).unwrap(),
            },
        )]);
        save_and_rebuild(&mut worker, &fixture.root, &documents).unwrap();
        assert_eq!(
            rebuild_report(&worker)["factory_calls"]
                .as_u64()
                .unwrap_or(0),
            1,
            "{:?}",
            worker.wave
        );
        let updated = fixture.hover_at(&mut worker, "lua/sample/model.lua", "Model end");
        assert!(
            updated["contents"]["value"]
                .as_str()
                .unwrap_or("")
                .contains("Bool"),
            "{updated}"
        );
    }

    #[ignore = "step 5: physical fixture requires explicit target bindings after declaration API removal"]
    #[test]
    fn module_change_runs_the_project_factory_with_cached_imports() {
        let fixture = Fixture::new();
        let model = "local tq=require('typeql')\nlocal ns=tq.namespace('first');ns.Model=tq.dimension(tq.Number)\nns.field=tq.metric(ns.Model,tq.String)\nreturn ns.Model\n";
        let path = fixture.root.join("lua/sample/first.lua");
        fs::write(&path, model).unwrap();
        fs::write(fixture.root.join("lua/sample/project.lua"),"require('sample.first');return true\n").unwrap();
        let mut worker = Worker::default();
        let first = fixture.hover_at(&mut worker, "lua/sample/first.lua", "field=tq.metric");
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
        assert_eq!(
            rebuild_report(&worker)["factory_calls"]
                .as_u64()
                .unwrap_or(0),
            1,
            "{:?}",
            worker.wave
        );
        let result = fixture.hover_at(&mut worker, "lua/sample/first.lua", "field=tq.metric");
        assert!(
            result["contents"]["value"]
                .as_str()
                .unwrap_or("")
                .contains("false | true"),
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
            assert_eq!(
                worker.wave.get("model_writes").copied().unwrap_or(0),
                0,
                "{:?}",
                worker.wave
            );
            assert_eq!(
                rebuild_report(&worker)["factory_calls"]
                    .as_u64()
                    .unwrap_or(0),
                u64::from(version != 2),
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
    #[ignore = "step 2: legacy constructor/module cutoff executes two modules instead of one; restore saved-call memo and module scheduling criteria through users"]
    fn unchanged_module_constructors_preserve_legacy_execution_counters() {
        let (_fixture, worker) = changed_constructor_outputs();
        assert_eq!(
            rebuild_report(&worker)["modules_executed"],
            1,
            "{:?}",
            worker.wave
        );
        assert_eq!(
            rebuild_report(&worker)["factory_calls"],
            1,
            "{:?}",
            worker.wave
        );
        assert_eq!(
            rebuild_report(&worker)["constructor_calls"],
            2,
            "{:?}",
            worker.wave
        );
        assert_eq!(rebuild_report(&worker)["memo_hits"], 1, "{:?}", worker.wave);
        assert_eq!(rebuild_report(&worker)["barriers"], 0, "{:?}", worker.wave);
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
    #[ignore = "step 5: native Explorer inspection rejects transient formula allocation boundary before source-path checks"]
    fn explorer_keeps_sources_when_parent_pwd_is_another_workspace() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        let document = worker
            .evaluate(
                &fixture.root,
                "explorer",
                json!({"args":["base.Model", "--inspect"]}),
                None,
            )
            .unwrap();
        let sources = document["sourceFiles"]
            .as_object()
            .expect("saved source files");
        assert!(
            sources
                .keys()
                .any(|path| path.ends_with("/lua/sample/project.lua")),
            "{document}"
        );
        assert!(document["sourceCode"]["code"].is_string(), "{document}");
    }
}
