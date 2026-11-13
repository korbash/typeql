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
    failure_inputs: Value,
    module_failures: std::collections::BTreeMap<String, String>,
    recipe_entered: bool,
    factory_required: bool,
    executed_modules: std::collections::BTreeSet<String>,
    /// Saved queries answered by executing Lua instead of the published
    /// revision (operation:reason). Explicit debt until steps 4-5.
    pub(crate) lua_fallbacks: std::collections::BTreeMap<String, u64>,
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
            self.modules(workspace, &host, None, true)?;
            let mut response = self.raw(workspace, &host, "model", json!({}), None, true)?;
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

            let errors = self.replay(workspace, &host, None, true, &response["work"])?;
            response["calculation_errors"] = json!(errors);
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
    ) -> Result<(), String> {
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
            json!({"roots":modules,"project":workspace.entrypoint}),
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
            let mut built_factory = false;
            let error = if let Some(error) = blocked {
                Some(format!("Module dependency failed: {error}"))
            } else {
                match self.raw(
                    workspace,
                    host,
                    "module",
                    json!({"name":name,"path":module["path"],"model":module["affects_project"]!=false}),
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
                    json!({"name":name,"path":module["path"],"message":error,"code":if error.contains("Syntax error cannot be localized") {"syntax_loader"} else {"module_failure"}}),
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
        Ok(())
    }
    fn replay(
        &mut self,
        workspace: &Workspace,
        host: &Host,
        explorer: Option<&Explorer>,
        builder: bool,
        work: &Value,
    ) -> Result<Vec<Value>, String> {
        let mut errors = Vec::new();
        let mut failed = std::collections::BTreeSet::new();
        let applications = work["applications"].as_array().cloned().unwrap_or_default();
        for (index, application) in applications.iter().enumerate() {
            self.report(index, applications.len());
            if self.cancelled() {
                return Err(REQUEST_CANCELLED.into());
            }
            if application["requires"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64)
                .any(|id| failed.contains(&id))
            {
                if let Some(id) = application["id"].as_u64() {
                    failed.insert(id);
                }
                continue;
            }
            let result = self.raw(
                workspace,
                host,
                "recalculate",
                json!({"application":application}),
                explorer,
                builder,
            );
            let message = match result {
                Ok(response) if response["ok"] == true => continue,
                Ok(response) if response["code"] == "input-conflict" => {
                    return Err(INPUTS_CHANGED.into())
                }
                Ok(response) if !self.recipe_entered || response["code"] == "resource-limit" => {
                    if let Some(id) = application["id"].as_u64() {
                        failed.insert(id);
                    }
                    errors.push(json!({"id":application["id"],"message":response["error"],"transient":true}));
                    continue;
                }
                Ok(response) => response["error"]
                    .as_str()
                    .unwrap_or("Calculation failed")
                    .to_owned(),
                Err(error) if error == REQUEST_CANCELLED || self.cancelled() => {
                    return Err(REQUEST_CANCELLED.into())
                }
                Err(error) if error == "Lua worker timed out" || !self.recipe_entered => {
                    if let Some(id) = application["id"].as_u64() {
                        failed.insert(id);
                    }
                    errors.push(json!({"id":application["id"],"message":error,"transient":true}));
                    continue;
                }
                Err(error) => error,
            };
            if let Some(id) = application["id"].as_u64() {
                failed.insert(id);
            }
            let recorded=self.raw(workspace,host,"calculation_error",
                json!({"id":application["id"],"message":message,"inputs":self.failure_inputs.clone()}),explorer,builder)?;
            if recorded["ok"] != true {
                return Err(recorded["error"]
                    .as_str()
                    .unwrap_or("Cannot record calculation failure")
                    .into());
            }
            errors.push(json!({"id":application["id"],"message":message}));
        }
        self.report(applications.len(), applications.len());
        for id in work["cycles"].as_array().into_iter().flatten() {
            if self.cancelled() {
                return Err(REQUEST_CANCELLED.into());
            }
            let message = "Cyclic cached calculation dependency";
            self.raw(
                workspace,
                host,
                "calculation_error",
                json!({"id":id,"message":message}),
                explorer,
                builder,
            )?;
            errors.push(json!({"id":id,"message":message}));
        }
        Ok(errors)
    }
    #[cfg(test)]
    pub fn recalculate(&mut self, root: &Path) -> Result<(), String> {
        let workspace = Workspace::load(root)?;
        let runtime = self.runtime(&workspace)?;
        runtime.wait(|| self.cancelled())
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
        }
        let mut diagnostic = None;
        if operation == "diagnostic" {
            let path = request["uri"]
                .as_str()
                .ok_or_else(|| "Missing diagnostic URI".to_owned())
                .and_then(crate::platform::uri_path)?;
            let path = crate::platform::normalized(&path);
            let mut packet = host.read_model(json!({"kind":"saved_source","path":path}))?;
            let errors = if packet["model"] == true {
                Some(host.read_model(json!({"kind":"diagnostics","path":path}))?)
            } else if packet["syntax"].as_array().is_some_and(|v| !v.is_empty()) {
                Some(packet["syntax"].clone())
            } else {
                None
            };
            if let Some(errors) = errors {
                let items:Vec<_>=errors.as_array().into_iter().flatten().filter(|error|error["path"].is_null() || error["path"].as_str()==Some(path.as_str())).map(|error|{let line=error["line"].as_u64().unwrap_or(1).saturating_sub(1);json!({"range":{"start":{"line":line,"character":0},"end":{"line":line,"character":1}},"severity":1,"source":"TypeQL","message":error["message"]})}).collect();
                packet["items"] = json!(items);
                return Ok(packet);
            }
            diagnostic = Some(packet);
        }
        let mut fallback = diagnostic.as_ref().map(|_| "unmodelled-file".to_owned());
        if matches!(operation, "hover" | "completion" | "definition") {
            fallback = Some("no-probe".into());
            let expression = if operation == "completion" {
                request["syntax"]["receiver"].as_str()
            } else if matches!(
                request["syntax"]["role"].as_str(),
                Some("method" | "metric_field")
            ) {
                // A runtime expression can name the enclosing assignment or
                // registry. These roles need call/member resolution, which the
                // flat canonical reader cannot perform from that container.
                None
            } else {
                request["syntax"]["runtime_expression"]
                    .as_str()
                    .or_else(|| request["syntax"]["expression"].as_str())
            };
            if let (Some(uri), Some(offset), Some(expression)) = (
                request["uri"].as_str(),
                request["syntax"]["probe_offset"].as_u64(),
                expression,
            ) {
                let packet=host.read_model(json!({"operation":operation,"path":crate::platform::normalized(&crate::platform::uri_path(uri)?),"offset":offset,"expression":expression}))?;
                if let Some(reason) = packet["fallback"].as_str() {
                    fallback = Some(reason.into());
                } else if let Some(result) =
                    crate::native_lsp::render(operation, &request, &packet, explorer)
                {
                    return Ok(result);
                } else {
                    fallback = Some("unrendered".into());
                }
            }
        }
        if operation == "explorer" {
            let packet = host.read_model(json!({"kind":"explorer","args":request["args"]}))?;
            if let Some(result) = packet.get("result") {
                return Ok(result.clone());
            }
            fallback = Some(packet["fallback"].as_str().unwrap_or("unread").into());
        }
        if let Some(reason) = fallback {
            *self
                .lua_fallbacks
                .entry(format!("{operation}:{reason}"))
                .or_default() += 1;
        }
        if let Some(explorer) = explorer {
            request["_explorer"] = serde_json::to_value(explorer).map_err(|e| e.to_string())?;
        }
        // Starting (or restarting) the executor has its own budget; the request
        // budget covers only this evaluation, so a cold start after an owner
        // restart or a killed executor cannot turn into a request timeout.
        let previous = self.deadline;
        self.deadline = Some(Deadline::new(Budget::Worker));
        let warmed = self.warm(workspace, &host, explorer).and_then(|fresh| {
            // A new executor loads the SDK on its first request; do that here.
            if fresh {
                self.raw(workspace, &host, "prepare", json!({}), explorer, false)?;
            }
            Ok(())
        });
        self.deadline = previous;
        warmed?;
        let previous = self.deadline;
        self.deadline = Some(
            if matches!(operation, "hover" | "completion" | "definition") {
                Deadline::new(Budget::Interactive)
            } else if self.restricted {
                Deadline::new(Budget::Editor)
            } else {
                Deadline::for_operation(operation)
            },
        );
        let response = self.raw(
            &workspace,
            &host,
            operation,
            request.clone(),
            explorer,
            false,
        );
        self.deadline = previous;
        let response = match response {
            Ok(response) => response,
            Err(failure) if failure == REQUEST_CANCELLED => return Err(failure),
            Err(failure) if diagnostic.is_some() => json!({"ok":false,"error":failure}),
            Err(failure) => return Err(failure),
        };
        if let Some(mut packet) = diagnostic {
            packet["items"] = if response["ok"] == true {
                response["result"].clone()
            } else {
                json!([{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},"severity":1,"source":"TypeQL","message":response["error"].as_str().unwrap_or("Lua request failed")}])
            };
            return Ok(packet);
        }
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
        self.recipe_entered = false;
        self.failure_inputs = Value::Null;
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
        self.recipe_entered = false;
        if !self.cancelled()
            && !matches!(&result,Err(error) if error==REQUEST_CANCELLED || error=="Lua worker timed out")
            && !result.as_ref().is_ok_and(|value| value["ok"] == true)
        {
            self.failure_inputs = host.observed_inputs(session).unwrap_or(Value::Null);
            self.recipe_entered = self.failure_inputs["recipe_entered"]
                .as_bool()
                .unwrap_or(false);
        }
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
            "marked",
            "checked_without_execution",
            "object_writes",
            "model_writes",
            "models_recomputed",
            "models_checked_without_execution",
            "type_inferences",
            "type_inference_hits",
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
            *self.wave.entry("recipes_executed".into()).or_default() +=
                value["recipes_executed"].as_u64().unwrap_or(0);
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
            // Match the installed SDK helper. Hashing a large debug-symbol
            // binary on each fresh owner is unrelated to model reuse.
            fs::create_dir_all(root.join("app/target/release")).unwrap();
            fs::copy(
                repository.join(format!(
                    "app/target/release/typeql-lsp{}",
                    std::env::consts::EXE_SUFFIX
                )),
                root.join(format!(
                    "app/target/release/typeql-lsp{}",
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
return function(options)
  local count = io.open("builds", "a"); count:write("x"); count:close()
  print("builder diagnostic")
  local project = tq.project()
  local model = project:dimension {
    name = options and options.name or "Fixture",
    doc = options and options.name,
    identity = tq.String,
    metrics = { field = tq.returns(tq[field_type]) },
  }

  return { project = project, base = { Model = model } }
end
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
            let path = self.root.join("consumer.lua");
            fs::write(&path, source).unwrap();
            if let Some(runtime) = &worker.runtime {
                runtime.did_save(&path);
            }
            let position = Position {
                line: source.lines().count() - 1,
                character: 17,
            };
            let syntax = syntax::hover(source, position).unwrap().unwrap();
            worker.evaluate(&self.root, "hover", json!({
                "source": source, "uri": file_uri(&path), "position": position, "syntax": syntax,
            }), None).unwrap()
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
        worker.recalculate(root)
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
            "return function() while true do end end",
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
            "local tq=require('typeql');return function() return {project=tq.project()} end",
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
    fn slow_dynamic_completion_on_a_current_model_reports_a_budget_error() {
        let fixture = Fixture::new();
        let source = "local p=require('sample.project')()\nlocal function slow()\n local deadline=os.clock()+2.5\n while os.clock()<deadline do end\n return p.base.Model\nend\nlocal value = slow().field\nreturn value\n";
        let path = fixture.root.join("consumer.lua");
        fs::write(&path, source).unwrap();
        let mut writer = Worker::default();
        writer
            .evaluate(
                &fixture.root,
                "diagnostic",
                json!({"uri":file_uri(&path)}),
                None,
            )
            .unwrap();
        let position = Position {
            line: 6,
            character: source.lines().nth(6).unwrap().find(".field").unwrap() + 3,
        };
        let syntax = syntax::completion(source, position).unwrap().unwrap();
        assert_eq!(syntax.receiver, "slow()");
        let mut reader = Worker::default();
        reader.attach(writer.runtime.as_ref().unwrap().clone());

        let start = Instant::now();
        let result = reader.evaluate(
            &fixture.root,
            "completion",
            json!({"uri":file_uri(&path),"source":source,"position":position,"syntax":syntax}),
            None,
        );

        assert_eq!(result.unwrap_err(), Deadline::reason(Budget::Interactive));
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[test]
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
            ("field = tq.returns", "**metric:**"),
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
                    .unwrap()
                    .contains(expected),
                "{needle}: {hover}"
            );
        }
    }

    #[test]
    fn canonical_snapshot_matches_lua_hover_completion_and_definition() {
        let fixture = Fixture::new();
        let mut legacy = Worker::default();
        let base="local p = require('sample.project')()\nlocal value = p.base.Model\nlocal result = value\n";
        let comparison = SOURCE.replace("p.base.Model.field", "p.base.Model.field:eq('x')");
        let path = fixture.root.join("consumer.lua");
        fs::write(&path, base).unwrap();
        let mut golden = serde_json::Map::new();
        for (case, base) in [
            ("dimension", base),
            ("metric", SOURCE),
            ("comparison", comparison.as_str()),
        ] {
            for operation in ["hover", "completion", "definition"] {
                let source = if operation == "completion" {
                    if case == "dimension" {
                        "local p = require('sample.project')()\nlocal value = p.base.Model\nlocal result = value.field\n"
                    } else if case == "comparison" {
                        "local p = require('sample.project')()\nlocal value = p.base.Model.field:eq('x')\nlocal result = value.no\n"
                    } else {
                        "local p = require('sample.project')()\nlocal value = p.base.Model.field\nlocal result = value.sub\n"
                    }
                } else {
                    base
                };
                let position = Position {
                    line: 2,
                    character: if operation == "completion" { 21 } else { 17 },
                };
                let syntax = if operation == "completion" {
                    serde_json::to_value(syntax::completion(source, position).unwrap().unwrap())
                        .unwrap()
                } else {
                    serde_json::to_value(syntax::hover(source, position).unwrap().unwrap()).unwrap()
                };
                if operation == "completion" && syntax["receiver"].is_null() {
                    continue;
                }
                fs::write(&path, source).unwrap();
                if let Some(runtime) = &legacy.runtime {
                    runtime.did_save(&path);
                }
                let request = json!({"source":source,"uri":file_uri(&path),"position":position,"syntax":syntax});
                let expected = legacy
                    .evaluate(&fixture.root, operation, request.clone(), None)
                    .unwrap();
                if case != "comparison" {
                    golden.insert(format!("{case}.{operation}"), expected.clone());
                }
                // A syntax-only definition can return before publishing the
                // changed document. Deliver its change wave before comparing
                // the read-only canonical path, which must never evaluate it.
                if operation == "definition" {
                    legacy
                        .evaluate(
                            &fixture.root,
                            "diagnostic",
                            json!({"uri":file_uri(&path),"source":source}),
                            None,
                        )
                        .unwrap();
                }
                let mut native = Worker::default();
                native.attach(legacy.runtime.as_ref().unwrap().clone());

                let actual = native
                    .evaluate(&fixture.root, operation, request.clone(), None)
                    .unwrap();
                if operation == "hover" && actual["contents"] != expected["contents"] {
                    eprintln!("packet={}",native.runtime.as_ref().unwrap().host.read_model(json!({"path":path,"offset":request["syntax"]["probe_offset"],"expression":request["syntax"]["expression"],"source":source})).unwrap());
                }
                assert_eq!(
                    rebuild_report(&native)["modules_executed"],
                    0,
                    "{operation} rebuilt an unchanged saved model"
                );
                if operation == "hover" {
                    assert_eq!(actual["contents"], expected["contents"]);
                } else {
                    let mut actual = actual;
                    if let Some(object) = actual.as_object_mut() {
                        object.remove("data");
                    }
                    assert_eq!(actual, expected);
                }
                // This reader borrowed the test's pool. Leave its lifetime with legacy.
            }
        }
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
    fn ready_declarations_match_lua_and_dependency_edits_invalidate_presentations() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        let source="local p = require('sample.project')()\nlocal value = p.base.Model\nlocal result = value\n";
        let path = fixture.root.join("consumer.lua");
        fs::write(&path, source).unwrap();
        let position = Position {
            line: 2,
            character: 17,
        };
        let syntax = syntax::hover(source, position).unwrap().unwrap();
        let request =
            json!({"source":source,"uri":file_uri(&path),"position":position,"syntax":syntax});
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
        let path = fixture.root.join("consumer.lua");
        fs::write(&path, SOURCE).unwrap();
        let mut worker = Worker::default();
        worker.prepare(&fixture.root, None);
        worker.runtime.as_ref().unwrap().wait(|| false).unwrap();
        let position = Position {
            line: 2,
            character: 17,
        };
        let syntax = syntax::hover(SOURCE, position).unwrap().unwrap();
        let request =
            json!({"source":SOURCE,"uri":file_uri(&path),"position":position,"syntax":syntax});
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
    fn opening_and_closing_saved_builders_preserves_the_graph_and_captured_scopes() {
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
            let offset = source.find("model =").unwrap();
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
        worker.recalculate(&fixture.root).unwrap();
        let prefix = &source[..source.find("model =").unwrap()];
        let position = Position {
            line: prefix.bytes().filter(|b| *b == b'\n').count(),
            character: prefix.rsplit('\n').next().unwrap().len(),
        };
        let result = worker.evaluate(&fixture.root, "hover", json!({"source":source,"uri":uri,"position":position,"syntax":syntax::hover(&source,position).unwrap().unwrap()}), None).unwrap();
        assert!(result.get("contents").is_some(), "{result}");
        assert_eq!(rebuild_report(&worker)["modules_executed"], 0);
    }

    #[test]
    fn different_builder_hovers_reuse_captured_scopes_and_rebuild_after_an_edit() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        let path = fixture.root.join("lua/sample/project.lua");
        let uri = file_uri(&path);
        let original = fs::read_to_string(&path).unwrap();
        for (generation, source) in [
            original.clone(),
            original.replace("tq[field_type]", "tq.Bool"),
        ]
        .iter()
        .enumerate()
        {
            fs::write(&path, source).unwrap();
            if let Some(runtime) = &worker.runtime {
                runtime.did_save(&path);
            }
            for token in ["model =", "field =", "model =", "field ="] {
                let offset = source.find(token).unwrap();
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
                            "syntax": syntax::hover(source, position).unwrap().unwrap(),
                        }),
                        None,
                    )
                    .unwrap();
                let markdown = result["contents"]["value"].as_str().unwrap();
                assert!(
                    markdown.contains(if generation == 0 { "String" } else { "Bool" }),
                    "{markdown}"
                );
                assert_eq!(fixture.builds(), generation + 1);
            }
        }
    }

    #[test]
    fn explicit_options_and_changed_consumer_expressions_do_not_use_the_default_project() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        fixture.hover(&mut worker, SOURCE, json!([]));
        // Hover may abbreviate the type to its visible registry alias Model.
        // The description still proves which option reached the builder.
        for name in ["First", "Second"] {
            let source = format!("local p = require('sample.project')({{ name = '{name}' }})\nlocal value = p.base.Model\nlocal result = value\n");
            let result = fixture.hover(&mut worker, &source, json!([]));
            assert!(
                result["contents"]["value"].as_str().unwrap().contains(name),
                "{name}: {result}"
            );
        }
        // Each saved consumer has its explicit factory instance plus the shared default model.
        assert_eq!(fixture.builds(), 3);
        fixture.hover(&mut worker, SOURCE, json!([]));
        assert_eq!(fixture.builds(), 3);
    }

    #[test]
    fn consumer_registry_mutations_do_not_leak_into_other_requests() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        let source = "local p = require('sample.project')()\nlocal value = p.base.Model.field\np.base.Model = nil\nlocal result = value\n";
        let result = fixture.hover(&mut worker, source, json!([]));
        assert!(result["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("String"));
        let result = fixture.hover(&mut worker, SOURCE, json!([]));
        assert!(result["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("String"));
        assert_eq!(fixture.builds(), 1);
    }

    #[test]
    fn cached_consumer_tracks_imports_that_only_return_builtin_values() {
        let fixture = Fixture::new();
        let kind = fixture.root.join("lua/kind.lua");
        fs::write(&kind, "return require('typeql').String").unwrap();
        let source="local tq=require('typeql')\nlocal kind=require('kind')\nlocal p=tq.project()\nlocal Model=p:dimension{name='Local',metrics={field=tq.returns(kind)}}\nlocal value=Model.field\nlocal result = value\n";
        let mut worker = Worker::default();
        let first = fixture.hover(&mut worker, source, json!([]));
        assert!(
            first["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("substring()"),
            "{first}"
        );
        fs::write(&kind, "return require('typeql').Number").unwrap();
        publish_saved_change(&worker, &kind).unwrap();
        let second = fixture.hover(&mut worker, source, json!([]));
        assert!(
            second["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("abs()"),
            "{second}"
        );
        let draft = "return require('typeql').Bool";
        let result=fixture.hover(&mut worker,source,json!([{"uri":file_uri(&kind),"source":draft,"probe_offsets":syntax::probe_offsets(draft).unwrap()}]));
        assert!(
            result["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("and_()"),
            "{result}"
        );
    }

    #[test]
    #[cfg(unix)]
    fn query_document_does_not_persist_lexical_snapshots_in_the_model() {
        let fixture = Fixture::new();
        let source = "os.execute('printf x >> \"'..os.getenv('TYPEQL_ROOT')..'/effects.txt\"')\nlocal tq=require('typeql')\nlocal p=tq.project()\nlocal Model=p:dimension{name='Local',metrics={field=tq.returns(tq.String)}}\nlocal value=Model.field\nlocal result = value\n";
        let mut worker = Worker::default();
        let mut names = None;
        for _ in 0..2 {
            assert!(
                fixture.hover(&mut worker, source, json!([]))["contents"]["value"]
                    .as_str()
                    .unwrap()
                    .contains("String")
            );
            let current = worker.runtime.as_ref().unwrap().report().unwrap()["names"].clone();
            if let Some(before) = &names {
                assert_eq!(&current, before, "query must preserve model metadata");
            } else {
                names = Some(current);
            }
        }
        assert_eq!(
            fs::read_to_string(fixture.root.join("effects.txt")).unwrap(),
            "xx"
        );
        assert_eq!(
            fixture.builds(),
            1,
            "query execution must not rebuild the saved model"
        );
        assert_eq!(
            worker
                .runtime
                .as_ref()
                .unwrap()
                .host
                .read_model(
                    json!({"kind":"query_input_counts","path":fixture.root.join("consumer.lua")})
                )
                .unwrap(),
            json!({"modules":0,"scopes":0})
        );
    }

    fn generated_change_propagation(
        modules: usize,
        current_response_limit: Option<Duration>,
    ) -> Duration {
        let fixture = Fixture::new();
        let mut factory = String::from("local tq=require('typeql')\nlocal modules={\n");
        for module in 0..modules {
            factory.push_str(&format!("require('sample.m{module}'),\n"));
        }
        factory.push_str("}\nreturn function() local p=tq.project();local base={}\n");
        for module in 0..modules {
            factory.push_str(&format!("base.Model{module}=modules[{}](p)\n", module + 1));
            let mut source=format!("local tq=require('typeql')\nlocal helper=tq.String\nreturn function(p)\n local Model=p:dimension('M{module}')\n");
            for field in 0..100 {
                let kind = if field < 2 { "helper" } else { "tq.String" };
                source.push_str(&format!(
                    " p:metrics(Model,{{field{field}=tq.returns({kind})}})\n"
                ));
            }
            source.push_str(" return Model\nend\n");
            fs::write(
                fixture.root.join(format!("lua/sample/m{module}.lua")),
                source,
            )
            .unwrap();
        }
        factory.push_str("return {project=p,base=base} end\n");
        fs::write(fixture.root.join("lua/sample/project.lua"), factory).unwrap();
        let source = SOURCE.replace("Model.field", &format!("Model{}.field99", modules - 1));
        let mut worker = Worker::default();
        let initial = fixture.hover(&mut worker, &source, Value::Null);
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
            "field99=tq.returns(tq.String)",
            "field99=tq.returns(tq.Bool)",
        );
        fs::write(&path, &edited).unwrap();
        worker.runtime.as_ref().unwrap().did_save(&path);
        let started = Instant::now();
        let updated = fixture.hover(&mut worker, &source, Value::Null);
        let elapsed = started.elapsed();
        assert!(
            updated["contents"]["value"]
                .as_str()
                .is_some_and(|s| s.contains("Bool") || s.contains("true")),
            "{updated}"
        );
        let report = rebuild_report(&worker);
        assert_eq!(report["modules_executed"], 1, "{report}");
        assert!(report["new_cells"].as_u64().unwrap() > 0, "{report}");
        if let Some(limit) = current_response_limit {
            assert!(elapsed <= limit, "{elapsed:?} exceeds {limit:?}");
        }
        elapsed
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
    fn imported_sdk_values_refresh_through_the_project_factory() {
        let fixture = Fixture::new();
        let path = fixture.root.join("lua/sample/kind.lua");
        fs::write(&path, "return require('typeql').String").unwrap();
        fs::write(fixture.root.join("lua/sample/model.lua"),"local tq=require('typeql')\nlocal kind=require('sample.kind')\nreturn function(p) local selected=tostring(kind)=='String' and tq.String or tq.Bool;return p:dimension{name='Fixture',identity=tq.Number,metrics={field=tq.returns(selected)}} end\n").unwrap();
        fs::write(fixture.root.join("lua/sample/project.lua"),"local tq=require('typeql')\nlocal model=require('sample.model')\nreturn function() local p=tq.project();return {project=p,base={Model=model(p)}} end\n").unwrap();
        let mut worker = Worker::default();
        let initial = fixture.hover(&mut worker, SOURCE, json!([]));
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
        let updated=fixture.hover(&mut worker,SOURCE,json!([{"uri":file_uri(&path),"source":edited,"probe_offsets":syntax::probe_offsets(edited).unwrap()}]));
        assert!(
            updated["contents"]["value"]
                .as_str()
                .unwrap_or("")
                .contains("not_()"),
            "{updated}"
        );
    }

    #[test]
    fn module_change_runs_the_project_factory_with_cached_imports() {
        let fixture = Fixture::new();
        let model = "local tq=require('typeql')\nreturn function(p)\n local Model=p:dimension{name='First',identity=tq.Number,metrics={field=tq.returns(tq.String)}}\n p:export{base={Model=Model}}\n return Model\nend\n";
        let path = fixture.root.join("lua/sample/first.lua");
        fs::write(&path, model).unwrap();
        fs::write(fixture.root.join("lua/sample/project.lua"),"local tq=require('typeql')\nlocal first=require('sample.first')\nreturn function() local p=tq.project();local Model=first(p);return {project=p,base={Model=Model}} end\n").unwrap();
        let mut worker = Worker::default();
        let first = fixture.hover(&mut worker, SOURCE, json!([]));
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
        let result=fixture.hover(&mut worker,SOURCE,json!([{"uri":file_uri(&path),"source":edited,"probe_offsets":syntax::probe_offsets(&edited).unwrap()}]));
        assert!(
            result["contents"]["value"]
                .as_str()
                .unwrap_or("")
                .contains("not_()"),
            "{result}"
        );
        // Closing the synthetic hover buffer is its own input change.
        save_and_rebuild(&mut worker, &fixture.root, &documents).unwrap();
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

    #[test]
    fn unchanged_module_constructors_reuse_saved_cell_outputs() {
        let fixture = Fixture::new();
        let first_path = fixture.root.join("lua/sample/first.lua");
        let first = "local tq=require('typeql')\nreturn function(p) local Row=p:dimension('Model',tq.String);p:metrics(Row,{field=tq.returns(tq.String)});return Row end\n";
        fs::write(&first_path, first).unwrap();
        fs::write(fixture.root.join("lua/sample/second.lua"), "local tq=require('typeql')\nreturn function(p) local Row=p:dimension('Other',tq.String);p:metrics(Row,{field=tq.returns(tq.String)});return Row end\n").unwrap();
        fs::write(fixture.root.join("lua/sample/project.lua"), "local tq=require('typeql')\nlocal first=require('sample.first');local second=require('sample.second')\nreturn function() local p=tq.project();return {project=p,base={Model=first(p),Other=second(p)}} end\n").unwrap();
        let mut worker = Worker::default();
        let initial = fixture.hover(&mut worker, SOURCE, json!([]));
        assert!(
            initial["contents"]["value"]
                .as_str()
                .unwrap_or("")
                .contains("String"),
            "{initial}"
        );
        let edited = first.replace("field=tq.returns(tq.String)", "field=tq.returns(tq.Bool)");
        let documents = std::collections::HashMap::from([(
            file_uri(&first_path),
            crate::requests::Document {
                text: edited.clone(),
                version: Some(1),
                probe_offsets: syntax::probe_offsets(&edited).unwrap(),
            },
        )]);
        save_and_rebuild(&mut worker, &fixture.root, &documents).unwrap();
        eprintln!("whole constructor memo: {:?}", worker.wave);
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
        let hover = fixture.hover(&mut worker, SOURCE, json!([{"uri":file_uri(&first_path),"source":edited,"probe_offsets":syntax::probe_offsets(&edited).unwrap()}]));
        assert!(
            hover["contents"]["value"]
                .as_str()
                .unwrap_or("")
                .contains("false | true"),
            "{hover}"
        );
    }

    #[test]
    fn recalculation_retains_an_exported_application_across_line_and_body_edits() {
        let fixture = Fixture::new();
        let model = "local tq=require('typeql')\nreturn function()\n local p=tq.project()\n return {project=p,queries={result=function() return tq.String end}}\nend\n";
        fs::write(fixture.root.join("lua/sample/project.lua"), model).unwrap();
        let consumer="local p=require('sample.project')()\nlocal value=require('typeql.runtime.definitions').call(p.queries.result)\nlocal result = value\n";
        let mut worker = Worker::default();
        let first = fixture.hover(&mut worker, consumer, json!([]));
        assert!(
            first["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("substring()"),
            "{first}"
        );
        fs::write(
            fixture.root.join("lua/sample/project.lua"),
            format!("\n{}", model.replace("tq.String", "tq.Number")),
        )
        .unwrap();
        let uri = file_uri(&fixture.root.join("consumer.lua"));
        let documents = std::collections::HashMap::from([(
            uri.clone(),
            crate::requests::Document {
                text: consumer.into(),
                version: Some(1),
                probe_offsets: syntax::probe_offsets(consumer).unwrap(),
            },
        )]);
        save_and_rebuild(&mut worker, &fixture.root, &documents).unwrap();
        let report = crate::requests::evaluate_diagnostic(
            &mut worker,
            &fixture.root,
            &json!({"textDocument":{"uri":uri}}),
        )
        .unwrap();
        assert_eq!(report, json!([]), "{report}");
        let result = fixture.hover(&mut worker, consumer, json!([]));
        assert!(
            result["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("abs()"),
            "{result}"
        );
    }

    #[test]
    fn restarts_after_a_worker_exits_and_does_not_retain_a_failed_generation() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        let path = fixture.root.join("consumer.lua");
        let source = "os.exit(0)\nlocal value=anything\n";
        fs::write(&path, source).unwrap();
        let position = Position {
            line: 1,
            character: 15,
        };
        assert!(worker.evaluate(&fixture.root,"hover",json!({"source":source,"uri":file_uri(&path),"position":position,"syntax":syntax::hover(source,position).unwrap().unwrap()}),None).is_err());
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
