//! The workspace executor runs Lua; request adapters forward saved operations.
use crate::deadline::{Budget, Deadline};
pub use crate::platform::file_uri;
use crate::{
    engine_host::{Endpoint, Host, ModuleCompletion},
    model_builder::ModelBuilder,
    protocol::{read_message, write_message},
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
#[cfg(test)]
#[path = "worker/editor_snapshot_tests.rs"]
mod editor_snapshot_tests;

use crate::saved::{
    CliRequest, DiagnosticItem, DiagnosticReport, EditorRead, FailureReason, RequestFailure,
    SavedReply, SavedRequest,
};
use typeql_core::read_model::{ExpressionRead, Namespace, Reference};
use typeql_core::{ModulePath, ModuleStep};

fn read_editor(host: &Host, request: EditorRead) -> Result<Value, RequestFailure> {
    use crate::saved::EditorPresentation::{Definition, Hover};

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
    let publication = host.published_revision()?;
    // Namespace navigation needs locations only. Completion still reads the
    // full member list and its types through expression_at.
    let call_sources = match (&presentation, &probe.reference) {
        (
            Hover { method: false, .. } | Definition { method: false },
            Some(Reference::Namespace {
                namespace,
                object: None,
            }),
        ) if !matches!(namespace, Namespace::Sdk) && probe.declaration.is_none() => {
            let sources = publication.model.namespace_sources(&path, namespace)?;
            return Ok(sources
                .as_ref()
                .map(|sources| crate::native_lsp::namespace_navigation(&presentation, sources))
                .unwrap_or_else(empty));
        }
        (
            Hover { .. },
            Some(Reference::Namespace {
                namespace: Namespace::Sdk,
                object: Some(_),
            }),
        ) => match probe.call_namespace {
            Some(namespace) => publication.model.namespace_sources(&path, &namespace)?,
            None => None,
        },
        _ => None,
    };
    let (sdk_callables, sdk_exports) = match probe.reference.as_ref() {
        Some(Reference::Namespace {
            namespace: Namespace::Sdk,
            ..
        }) => publication.sdk.entries(),
        _ => (Vec::new(), Vec::new()),
    };
    let mut view = publication
        .model
        .expression_at(
            ExpressionRead {
                path,
                expression: probe.expression,
                declaration: probe.declaration,
                reference: probe.reference,
                sdk_callables,
                sdk_exports,
            },
            probe.access,
        )
        .map_err(RequestFailure::from)?;
    if let (crate::saved::EditorPresentation::Hover { method: false, .. }, Some(view)) =
        (&presentation, &mut view)
    {
        publication
            .model
            .present_formula(view)
            .map_err(RequestFailure::from)?;
    }
    Ok(view
        .as_ref()
        .and_then(|view| {
            crate::native_lsp::render(
                &presentation,
                view,
                explorer.as_ref(),
                call_sources.as_ref(),
            )
        })
        .unwrap_or_else(empty))
}
fn receive_reply(
    output: &mpsc::Receiver<Result<Option<Value>, String>>,
    cancellation: Option<&Arc<AtomicBool>>,
    deadline: Option<Deadline>,
) -> Result<Value, RequestFailure> {
    loop {
        if cancellation.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return Err(RequestFailure::cancelled());
        }
        let wait = deadline.map_or(Duration::from_millis(2), |deadline| {
            deadline.remaining().min(Duration::from_millis(2))
        });
        // Even a zero-duration receive checks the ready queue first. A
        // completed reply is never replaced by a simultaneous budget expiry.
        match output.recv_timeout(wait) {
            Ok(Ok(Some(value))) => return Ok(value),
            Ok(Ok(None)) => return Err("Lua worker exited without a response".into()),
            Ok(Err(error)) => return Err(error.into()),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("Lua worker response channel closed".into())
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(deadline) = deadline.filter(|d| d.expired()) {
                    return Err(deadline.failure());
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
    resources: std::collections::BTreeMap<std::path::PathBuf, Option<crate::inputs::Stamp>>,
}
#[cfg(feature = "sql-check")]
static PROBE_LUA_START: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(feature = "sql-check")]
pub fn probe_lua_start_time() -> std::time::Duration {
    std::time::Duration::from_nanos(PROBE_LUA_START.load(Ordering::Relaxed))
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
            let _ = self.host.disconnect(self.session);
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
        cancellation: Option<&Arc<AtomicBool>>,
        deadline: Option<Deadline>,
    ) -> Result<Self, RequestFailure> {
        #[cfg(feature = "sql-check")]
        let started = std::time::Instant::now();
        let resources = resources(workspace)?;
        let endpoint = host
            .connect_cancellable(|| {
                cancellation.is_some_and(|flag| flag.load(Ordering::Acquire))
                    || deadline.is_some_and(Deadline::expired)
            })
            .map_err(|error| {
                if error.reason == FailureReason::Cancelled
                    && deadline.is_some_and(Deadline::expired)
                    && !cancellation.is_some_and(|flag| flag.load(Ordering::Acquire))
                {
                    deadline.unwrap().failure()
                } else {
                    error
                }
            })?;
        let mut command = Command::new(crate::platform::worker_binary()?);
        workspace.configure(&mut command);
        command
            .env("TYPEQL_ENGINE_SESSION", endpoint.session.to_string())
            .env("TYPEQL_LSP_RESTRICT", if restricted { "1" } else { "0" });
        inherit(&mut command, &endpoint)?;
        let mut child = command
            .arg("worker")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("cannot start Lua worker: {e}"))?;
        #[cfg(feature = "sql-check")]
        PROBE_LUA_START.fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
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
            resources,
        })
    }
}
fn resources(
    workspace: &Workspace,
) -> Result<std::collections::BTreeMap<std::path::PathBuf, Option<crate::inputs::Stamp>>, String> {
    Ok(crate::inputs::sdk_sources(&workspace.library)?
        .into_iter()
        .chain([workspace.syntax_helper_path()])
        .map(|path| {
            let stamp = crate::inputs::Stamp::at(&path);
            (path, stamp)
        })
        .collect())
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
    run_remote_with_host(&host, command)
}

pub(crate) fn run_remote_with_host(
    host: &Host,
    command: &mut Command,
) -> Result<std::process::ExitStatus, String> {
    let endpoint = host.connect()?;
    command.env("TYPEQL_ENGINE_SESSION", endpoint.session.to_string());
    inherit_mode(command, &endpoint, false)?;
    let engine = host.bind_script(endpoint.session)?;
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
    let disconnected = host.disconnect(session);
    result.and_then(|status| disconnected.map(|()| status))
}
#[derive(Default)]
pub struct Worker {
    deadline: Option<Deadline>,
    wave: std::collections::BTreeMap<String, u64>,
    restricted: bool,
    cancellation: Option<Arc<AtomicBool>>,
    process: Option<Process>,
    runtime: Option<Arc<ModelBuilder>>,
    builder_host: Option<Host>,
    #[cfg(test)]
    pub(crate) panic_in_module: Arc<AtomicBool>,
}
#[derive(Debug)]
pub(crate) struct BuildStats {
    pub(crate) factory_calls: u64,
    pub(crate) constructor_calls: u64,
}

fn module_result(response: &Value) -> Result<Option<String>, RequestFailure> {
    if response["ok"] == true {
        return Ok(None);
    }
    let message = response["error"]
        .as_str()
        .unwrap_or("Module calculation failed");
    match response["code"].as_str() {
        Some("input-conflict") => Err(RequestFailure::new(FailureReason::InputsChanged, message)),
        None | Some("invalid-request") => response["cause"]
            .as_str()
            .map(|cause| Some(cause.into()))
            .ok_or_else(|| RequestFailure::from("Lua module failure has no diagnostic cause")),
        Some(_) => Err(message.into()),
    }
}

#[cfg(test)]
#[test]
fn module_failures_preserve_the_boundary_between_diagnostics_and_build_errors() {
    for code in ["storage", "internal", "resource-limit"] {
        let message = format!("{code} error");
        let failure = module_result(&json!({"ok":false,"code":code,"error":message})).unwrap_err();
        assert_eq!(failure.reason, FailureReason::Internal);
        assert_eq!(failure.message, message);
    }
    let diagnostic = module_result(
        &json!({"ok":false,"code":"invalid-request","error":"diagnostic context","cause":"bad expression"}),
    );
    assert_eq!(diagnostic.unwrap().as_deref(), Some("bad expression"));
    let stale = module_result(&json!({"ok":false,"code":"input-conflict","error":"files changed"}));
    assert_eq!(stale.unwrap_err().reason, FailureReason::InputsChanged);
}

fn log_module_failure(workspace: &Workspace, module: &ModulePath, reason: &str) {
    crate::journal::event(
        &workspace.root,
        "module.failed",
        json!({"name":module.name,"reason":reason}),
    );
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
        crate::journal::event(&workspace.root, "wave.begin", json!({}));
    }
    fn wave_end(&self, workspace: &Workspace) {
        crate::journal::event(&workspace.root, "wave.end", json!({"counts":self.wave}));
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
        typeql_core::interrupt::install(flag.clone());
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
    pub fn prepare(&mut self, root: &Path) {
        let result = (|| {
            let workspace = Workspace::load(root)?;
            self.runtime(&workspace)?.wait(|| self.cancelled())
        })();
        if let Err(error) = result {
            eprintln!("typeql: cannot prepare saved model: {error}");
        }
    }
    fn warm(&mut self, workspace: &Workspace, host: &Host) -> Result<(), RequestFailure> {
        if let Some(process) = &self.process {
            if process.project != workspace.root || resources(workspace)? != process.resources {
                self.process = None;
            }
        }
        if self.process.is_none() {
            self.process = Some(Process::start(
                workspace,
                host.clone(),
                self.restricted,
                self.cancellation.as_ref(),
                self.deadline,
            )?);
        }
        Ok(())
    }
    pub(crate) fn build_model(
        &mut self,
        workspace: &Workspace,
        pending: &std::collections::BTreeMap<String, Option<String>>,
    ) -> Result<BuildStats, RequestFailure> {
        self.wave_begin(workspace);
        let previous = self.deadline;
        self.deadline = Some(previous.unwrap_or_else(|| Deadline::new(Budget::Rebuild)));
        let result: Result<BuildStats, RequestFailure> = (|| {
            let host = self.builder_host.as_ref().unwrap().clone();
            self.warm(workspace, &host)?;
            let candidates = pending.keys().map(std::path::PathBuf::from)
                .filter_map(|path| {
                    let name = workspace.module_name(&path)?;
                    Some(ModulePath {
                        name,
                        path: crate::platform::normalized(&path),
                    })
                })
                .collect();
            let cancellation = self.cancellation.clone();
            let deadline = self.deadline.unwrap();
            let check = || {
                if cancellation
                    .as_ref()
                    .is_some_and(|flag| flag.load(Ordering::Acquire))
                {
                    return Err(RequestFailure::cancelled());
                }
                if Instant::now() >= deadline.at {
                    return Err(deadline.failure());
                }
                Ok(())
            };
            host.run_module_plan(candidates, check, |step| {
                Ok(match step {
                    ModuleStep::Execute(module) => {
                        let result = self.raw(
                            workspace,
                            &host,
                            "module",
                            json!({"name":module.name,"path":module.path}),
                            true,
                        )?;
                        #[cfg(test)]
                        if self.panic_in_module.swap(false, Ordering::AcqRel) {
                            panic!("injected panic after executing {}", module.name);
                        }
                        if let Some(wait) = result.get("deferred") {
                            ModuleCompletion::Deferred {
                                module,
                                call: serde_json::from_value(wait.clone())
                                    .map_err(|error| error.to_string())?,
                            }
                        } else {
                            match result["module_failure"]
                                .as_str()
                                .map(str::to_owned)
                                .or(module_result(&result)?)
                            {
                                None => ModuleCompletion::Executed,
                                Some(message) => {
                                    log_module_failure(workspace, &module, &message);
                                    ModuleCompletion::Failed { module, message }
                                }
                            }
                        }
                    }
                    ModuleStep::Remove(module) => {
                        let reply = self.raw(
                            workspace,
                            &host,
                            "forget_module",
                            json!({"name":module.name,"path":module.path}),
                            true,
                        )?;
                        if let Some(message) = module_result(&reply)? {
                            return Err(message.into());
                        }
                        ModuleCompletion::Removed(module)
                    }
                    ModuleStep::UnresolvedCall { module, call } =>
                        ModuleCompletion::Unresolved { module, call },
                    ModuleStep::Complete => {
                        unreachable!("only runnable module steps are delivered")
                    }
                })
            })?;
            Ok(BuildStats {
                factory_calls: self.wave.get("factories_executed").copied().unwrap_or(0),
                constructor_calls: self.wave.get("constructors_executed").copied().unwrap_or(0),
            })
        })();
        self.deadline = previous;
        self.wave_end(workspace);
        if let Err(error) = &result {
            crate::journal::event(
                &workspace.root,
                "wave.failed",
                json!({"reason":error.reason,"message":error.message}),
            );
        }
        result
    }
    fn saved_runtime(&mut self, root: &Path) -> Result<Arc<ModelBuilder>, RequestFailure> {
        let workspace = Workspace::load(root)?;
        workspace.verify_current_selection()?;
        let runtime = self.runtime(&workspace)?;
        if self.cancelled() {
            return Err(RequestFailure::cancelled());
        }
        Ok(runtime)
    }

    pub(crate) fn evaluate_saved(
        &mut self,
        root: &Path,
        request: SavedRequest,
    ) -> Result<SavedReply, RequestFailure> {
        self.saved_runtime(root)?
            .execute_saved(request, || self.cancelled())
    }

    pub(crate) fn query_saved(
        &mut self,
        workspace: &Workspace,
        request: SavedRequest,
    ) -> Result<SavedReply, RequestFailure> {
        let host = self
            .builder_host
            .as_ref()
            .ok_or("Only the workspace executor can run saved operations")?
            .clone();
        let core_error = RequestFailure::from;
        match request {
            SavedRequest::Editor(request) => read_editor(&host, request).map(SavedReply::Editor),
            SavedRequest::Check => host
                .published()?
                .checked_diagnostics(None)
                .map_err(core_error)
                .and_then(|reply| crate::saved::wire(reply).map_err(RequestFailure::from))
                .map(SavedReply::Checked),
            SavedRequest::Diagnostic { path } => {
                let (source, errors) = host
                    .published()?
                    .document_diagnostics(&path)
                    .map_err(core_error)?;
                let items = errors
                    .into_iter()
                    .map(DiagnosticItem::from_saved)
                    .collect();
                Ok(SavedReply::Diagnostic(DiagnosticReport {
                    source: Some(source),
                    items,
                }))
            }
            SavedRequest::ExplorerCatalog => host
                .published()?
                .explorer_catalog()
                .map_err(core_error)
                .and_then(|reply| crate::saved::wire(reply).map_err(RequestFailure::from))
                .map(SavedReply::Explorer),
            SavedRequest::LookupObject { namespace, name } => host
                .published()?
                .lookup_object(&namespace, &name)
                .map(SavedReply::ObjectLookup)
                .map_err(core_error),
            SavedRequest::Inspect(target) => host
                .published()?
                .inspect(target)
                .map_err(core_error)
                .and_then(|reply| crate::saved::wire(reply).map_err(RequestFailure::from))
                .map(SavedReply::Inspection),
            SavedRequest::InspectModel(selector) => host
                .published()?
                .inspect_model(selector)
                .map_err(core_error)
                .and_then(|reply| crate::saved::wire(reply).map_err(RequestFailure::from))
                .map(SavedReply::ModelInspection),
            SavedRequest::Schema => host
                .published()?
                .schema()
                .map(SavedReply::Schema)
                .map_err(core_error),
            SavedRequest::DataTests => host
                .published()?
                .data_tests()
                .map(SavedReply::DataTests)
                .map_err(core_error),
            SavedRequest::RefreshPlan { request, base_only } => {
                // Check declarations on the same saved revision used to plan,
                // including when a save arrives during adapter discovery.
                let model = host.published()?;
                let errors = model.diagnostics(None)?;
                if !errors.is_empty() {
                    return Err(crate::saved::wire(errors)?.to_string().into());
                }
                let plan = if base_only {
                    model.refresh_base_plan(&request)?
                } else {
                    model.refresh_plan(&request)?
                };
                Ok(SavedReply::RefreshPlan(Box::new(plan)))
            }
            SavedRequest::HistoryDelivery {
                preview,
                generation,
                registry,
            } => {
                let model = host.published()?;
                let errors = model.diagnostics(None)?;
                if !errors.is_empty() {
                    return Err(crate::saved::wire(errors)?.to_string().into());
                }
                Ok(SavedReply::HistoryDelivery(model.history_delivery(
                    &preview,
                    &generation,
                    &registry,
                )?))
            }
            SavedRequest::ReadBindings { profile } => {
                let (build, bindings) = host.published()?.read_bindings(profile)?;
                Ok(SavedReply::ReadBindings { build, bindings })
            }
            SavedRequest::CompileRelease {
                request,
                manifest,
                predecessors,
                database,
            } => {
                let projection = host.published()?.compile_release(
                    *request,
                    &manifest,
                    &predecessors,
                    &database,
                )?;
                SavedReply::compiled(projection, None)
            }
            SavedRequest::RefreshRelease {
                scope,
                dialect,
                snapshot,
            } => {
                let model = host.published()?;
                let errors = model.checked_diagnostics(None)?;
                if !errors.is_empty() {
                    return Err(crate::saved::wire(errors)?.to_string().into());
                }
                let release = model.refresh_release(scope, dialect, snapshot.as_deref())?;
                Ok(SavedReply::RefreshRelease(Box::new(release)))
            }
            SavedRequest::StatisticsManifest {
                scope,
                slice,
                registries,
            } => {
                let model = host.published()?;
                let manifest =
                    crate::saved::statistics_manifest(&model, scope, slice, &registries)?;
                Ok(SavedReply::StatisticsManifest(Box::new(manifest)))
            }
            SavedRequest::StatisticsReport(input) => {
                let model = host.published()?;
                if let Some(crate::saved::OriginalManifest::History(history)) = &input.original {
                    let report = input.verification(&model, history)?;
                    return Ok(SavedReply::StatisticsReport(crate::saved::wire(report)?));
                }
                let (current, context) = input.current(&model)?;
                let report = current.accept(&input.run, &context);
                Ok(SavedReply::StatisticsReport(crate::saved::wire(report)?))
            }
            SavedRequest::VerificationManifest { scope, slice, request } => {
                let context = crate::saved::verification_context(scope, Some(slice))?;
                let plan = host.published()?.verification_manifest(&request, &context)?;
                Ok(SavedReply::VerificationManifest(Box::new(plan)))
            }
            SavedRequest::CompileSql {
                request,
                statistics,
                budget_ms,
                bind_slot,
            } => {
                // Diagnostics, statistics, planning and slot proofs must all
                // see the same saved revision, even across a concurrent save.
                let model = host.published()?;
                let errors = model.diagnostics(None)?;
                if !errors.is_empty() {
                    return Err(crate::saved::wire(errors)?.to_string().into());
                }
                let snapshot = match statistics {
                    Some(input) => {
                        let (current, context) = input.current(&model)?;
                        match &input.original {
                            Some(crate::saved::OriginalManifest::Full(manifest)) => {
                                current.planning_snapshot(manifest, &input.run, &context)
                            }
                            Some(crate::saved::OriginalManifest::History(history)) => {
                                input.verification(&model, history)?.acceptance.snapshot
                            }
                            Some(crate::saved::OriginalManifest::Digest(key)) => {
                                // A local model revision alone does not identify a manifest.
                                if *key != crate::saved::manifest_digest(&current)? {
                                    return Ok(SavedReply::OriginalManifestRequired);
                                }
                                current.planning_snapshot(&current, &input.run, &context)
                            }
                            None => current.accept(&input.run, &context).snapshot,
                        }
                    }
                    None => Default::default(),
                };
                let request = typeql_core::read_model::ExplorerRequest::Compile(*request);
                let result = match budget_ms {
                    Some(budget_ms) => model.explorer_with_cost(
                        request, typeql_core::statistics::PlanningOptions { snapshot, budget_ms },
                    )?,
                    None => model.explorer(request)?,
                };
                let typeql_core::read_model::ExplorerOutput::Compiled(projection) = result else {
                    return Err("unexpected display response".into());
                };
                let bind = bind_slot && projection.query.dialect == "snowflake";
                SavedReply::compiled(*projection, bind.then_some(&model))
            }
            SavedRequest::Explorer(request) => host
                .published()?
                .explorer(*request)
                .map_err(core_error)
                .and_then(|reply| crate::saved::wire(reply).map_err(RequestFailure::from))
                .map(SavedReply::Explorer),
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
    ) -> Result<Value, RequestFailure> {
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
        let response = self.raw(workspace, host, "cli", request, false);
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
        builder: bool,
    ) -> Result<Value, RequestFailure> {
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
        let result = self.raw_inner(workspace, host, operation, request, builder);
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
        builder: bool,
    ) -> Result<Value, RequestFailure> {
        let unit_started = Instant::now();
        crate::journal::event(
            &workspace.root,
            "worker.start",
            json!({"operation":operation}),
        );
        if self.cancelled() {
            return Err(RequestFailure::cancelled());
        }
        if !builder || self.process.is_none() {
            self.warm(workspace, host)?;
        }
        let mut process = self.process.take().unwrap();
        process.asynchronous_close = false;
        let session = process.session;
        let binding = host.bind(session, builder);
        let result = (|| {
            let engine = loop {
                if self.cancelled() {
                    return Err(RequestFailure::cancelled());
                }
                if self.budget_expired() {
                    return Err(self.deadline.unwrap().failure());
                }
                match binding.recv_timeout(Duration::from_millis(2)) {
                    Ok(result) => break result?,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(e) => return Err(e.to_string().into()),
                }
            };
            write_message(
                &mut process.input,
                &json!({"engine":engine.engine,"reset_binding":engine.reset,"operation":operation,"request":request,"builder":builder}),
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
            json!({"operation":operation,"elapsed_ms":unit_started.elapsed().as_millis(),"reason":match &result {Ok(v) if v["ok"]==true=>"completed",Ok(_)=>"calculation error",Err(e)=>e.message.as_str()},"storage":result.as_ref().ok().map(|v|&v["storage"])}),
        );
        if let Ok(value) = &result {
            if !builder {
                for module in value["module_events"].as_array().into_iter().flatten() {
                    crate::journal::event(&workspace.root, "module", module.clone());
                }
            }
            if let Some(count) = value["constructors_executed"].as_u64().filter(|n| *n > 0) {
                crate::journal::event(&workspace.root, "constructors", json!({"executed":count}));
            }
        }
        let value = result?;
        for key in ["object_writes", "record_write_bytes"] {
            if let Some(count) = value["storage"][key].as_u64() {
                self.wave.insert(key.into(), count);
            }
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
        json!({"methods":t["methods"],"storage":response["storage"],"operation":operation,"error":response["error"],"calls":t["calls"],"sent_bytes":t["sent_bytes"],"received_bytes":t["received_bytes"],"host_ns":host,"transport_ns":exchange.saturating_sub(host),"lua_ns":wall.saturating_sub(exchange),"wall_ns":wall,"top_count":top_count,"top_time":top_time,"modules":response["module_events"]})
    );
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod handle_lifetime;
