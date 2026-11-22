//! Semantic state belongs to this thread, never to a disposable Lua process.
use crate::{protocol, saved::RequestFailure, workspace::Workspace};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    path::PathBuf,
    sync::{mpsc, Arc, Mutex, RwLock},
    thread::JoinHandle,
    time::Instant,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::mpsc as channel,
};
use typeql_core::lua_boundary::{CallMemo, LuaRequest, LuaResponse, StorageRequest};
use typeql_core::{
    CoreError, Engine, EngineInputs, ModulePath, ModulePlan, ModuleStep, Transaction,
};
use typeql_protocol::engine::{self, Call, Reply, VERSION};

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineBinding {
    pub engine: u64,
    pub reset: bool,
}

type Answer<T, E = String> = mpsc::Sender<Result<T, E>>;
type Published = Arc<RwLock<Option<typeql_core::PublishedModel>>>;
fn normalized_workspace(mut workspace: Workspace) -> Workspace {
    workspace.root = PathBuf::from(crate::platform::normalized(&workspace.root));
    workspace.library = PathBuf::from(crate::platform::normalized(&workspace.library));
    workspace
}
enum Message {
    Connect(Answer<Endpoint>),
    Bind(u64, bool, Answer<EngineBinding>),
    Script(u64, ScriptEnvironment, Answer<u64>),
    Batch(
        u64,
        Vec<IncomingCall>,
        tokio::sync::oneshot::Sender<Vec<Reply>>,
    ),
    Disconnect(u64),
    Quiesce(u64, Answer<()>),
    RebuildBegin(Answer<()>),
    PlanModules(ModulePath, Answer<(ModulePlan, ModuleStep), RequestFailure>),
    ModuleFinished(
        ModulePlan,
        ModuleCompletion,
        Answer<(ModulePlan, ModuleStep), RequestFailure>,
    ),
    RebuildFinish(
        bool,
        BTreeMap<String, Option<String>>,
        Answer<RebuildOutcome>,
    ),
    Refresh(
        Workspace,
        crate::inputs::Snapshot,
        Answer<(), RequestFailure>,
    ),
    Stats(Answer<Value>),
    #[cfg(test)]
    CheckSpecReferences(u64, Vec<String>, Answer<(), CoreError>),
    EnvironmentNames(Answer<BTreeSet<String>>),
    Stop,
}

pub(crate) enum ModuleCompletion {
    Executed,
    Failed {
        module: ModulePath,
        message: String,
        dependency: Option<String>,
        project: bool,
    },
    ProjectLoaded,
}

/// Only the child endpoint crosses a process boundary. No listening TCP port.
pub struct Endpoint {
    pub session: u64,
    #[cfg(unix)]
    pub stream: std::os::unix::net::UnixStream,
    #[cfg(windows)]
    pub pipe: String,
}
#[derive(Clone)]
pub struct Host {
    published: Published,
    sender: channel::UnboundedSender<Message>,
    _lifetime: Option<Arc<Lifetime>>,
    remote: Option<crate::workspace_owner::Client>,
    saved_files: Option<typeql_core::SavedFiles>,
}
struct Lifetime {
    sender: channel::UnboundedSender<Message>,
    thread: Mutex<Option<JoinHandle<()>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
}
impl Drop for Lifetime {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        let _ = self.sender.send(Message::Stop);
        if let Some(thread) = self.thread.get_mut().unwrap().take() {
            let _ = thread.join();
        }
    }
}
impl Host {
    pub(crate) fn saved_files(&self) -> Option<typeql_core::SavedFiles> {
        self.saved_files.clone()
    }
    pub fn start(workspace: Workspace) -> Result<Self, String> {
        Ok(Self::remote(crate::workspace_owner::Client::connect(
            &workspace,
        )?))
    }
    pub(crate) fn remote(client: crate::workspace_owner::Client) -> Self {
        let (sender, _) = channel::unbounded_channel();
        Self {
            published: Default::default(),
            sender,
            _lifetime: None,
            remote: Some(client),
            saved_files: None,
        }
    }
    pub(crate) fn start_owned(workspace: Workspace) -> Result<Self, String> {
        Self::start_owned_with_inputs(workspace, None)
    }
    pub(crate) fn start_owned_with_inputs(
        workspace: Workspace,
        model_inputs: Option<Value>,
    ) -> Result<Self, String> {
        let workspace = normalized_workspace(workspace);
        let (sender, mut receiver) = channel::unbounded_channel();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopping = stop.clone();
        let send = sender.clone();
        let published: Published = Default::default();
        let read_models = published.clone();
        let (initialized, ready) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("typeql-engine".into())
            .spawn(move || {
                let result = crate::saved::catch_request_panic("Semantic engine", || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                let tasks = tokio::task::LocalSet::new();
                tasks.block_on(&runtime, async {
                    let mut state=match State::new(workspace,model_inputs) {
                        Ok(mut state)=>{state.published=read_models.clone();*state.published.write().unwrap()=Some(state.engines[&1].engine.published().unwrap());state},
                        Err(error)=>{let _=initialized.send(Err(error.to_string()));return;}
                    };
                    if initialized.send(state.engines[&1].engine.saved_files().map_err(|e|e.to_string())).is_err(){state.shutdown();return;}
                    let mut tick = tokio::time::interval(std::time::Duration::from_millis(5));
                    loop {
                        let message =
                            tokio::select! {biased; message=receiver.recv()=>message,_=tokio::task::yield_now(), if state.runnable()=>None,_=tick.tick()=>None};
                        if stopping.load(std::sync::atomic::Ordering::Acquire) {
                            break;
                        }
                        match message {
                            Some(Message::Connect(answer)) => {
                                let _ = answer.send(state.connect(send.clone()));
                            }
                            Some(Message::Bind(session, builder, answer)) => {
                                state
                                    .bindings
                                    .push_back((session, builder, answer))
                            }
                            Some(Message::Script(session,environment,answer)) => {state.scripts.push_back((session,environment,answer));}
                            Some(Message::Batch(session, calls, answer)) => {
                                state.pending.push_back(Batch {
                                    session,
                                    calls: calls.into(),
                                    replies: Vec::new(),
                                    answer,
                                })
                            }
                            Some(Message::Disconnect(session)) => state.disconnect(session),
                            Some(Message::Quiesce(session,answer)) => {state.disconnect(session);let _=answer.send(Ok(()));}
                            Some(Message::RebuildBegin(answer)) => {let result=state.rebuild_begin();let _=answer.send(result.map_err(|e|e.to_string()));}
                            Some(Message::PlanModules(root, answer)) => {
                                let result = state.rebuild_step(|engine| {
                                    #[cfg(test)]
                                    if root.name == "panic-during-module-plan" {
                                        engine.with(|| panic!("injected engine module planning panic"));
                                    }
                                    let mut plan = engine.plan_modules(Some(root))?;
                                    let step = engine.advance_modules(&mut plan, false)?;
                                    Ok((plan, step))
                                });
                                let _ = answer.send(result.map_err(RequestFailure::from));
                            }
                            Some(Message::ModuleFinished(mut plan, completion, answer)) => {
                                let result = state.rebuild_step(|engine| {
                                    let project = match completion {
                                        ModuleCompletion::Executed => false,
                                        ModuleCompletion::ProjectLoaded => true,
                                        ModuleCompletion::Failed { module, message, dependency, project } => {
                                            engine.record_module_failure(module, message, dependency)?;
                                            project
                                        }
                                    };
                                    let step = engine.advance_modules(&mut plan, project)?;
                                    Ok((plan, step))
                                });
                                let _ = answer.send(result.map_err(RequestFailure::from));
                            }
                            Some(Message::RebuildFinish(success,pending,answer)) => {let result=state.rebuild_finish(success,pending);let _=answer.send(result.map_err(|e|e.to_string()));}
                            Some(Message::Refresh(workspace, snapshot, answer)) => {
                                state.refreshes.push_back((workspace, snapshot, answer))
                            }
                            #[cfg(test)]
                            Some(Message::CheckSpecReferences(session, references, answer)) => {
                                let result = state.sessions.get(&session)
                                    .and_then(|session| session.engine)
                                    .and_then(|engine| state.engines.get(&engine))
                                    .ok_or_else(|| CoreError::Internal("spec engine disconnected".into()))
                                    .and_then(|engine| engine.engine.check_references(&references));
                                let _ = answer.send(result);
                            }
                            Some(Message::Stats(answer)) => {
                                let mut stats=state.stats();stats["saved_script_reserved"]=json!(state.sessions.values().any(Session::saved_script));
                                let _ = answer.send(Ok(stats));
                            }
                            Some(Message::EnvironmentNames(answer)) => { let mut names=BTreeSet::new();for engine in state.engines.values() { if let Ok(found)=engine.engine.environment_names() { names.extend(found); } } let _=answer.send(Ok(names)); }
                            Some(Message::Stop) => break,
                            None => {}
                        }
                        state.drive();
                    }
                    state.shutdown();
                });
                });
                // The receiver is still open here, so later actor calls cannot
                // observe a terminated engine with an accessible old publication.
                read_models.write().unwrap_or_else(|error| error.into_inner()).take();
                read_models.clear_poison();
                if let Err(failure) = result {
                    eprintln!("typeql: {failure}");
                }
            })
            .map_err(|e| e.to_string())?;
        let saved_files = match ready.recv().map_err(|e| e.to_string())? {
            Ok(files) => files,
            Err(error) => {
                let _ = thread.join();
                return Err(error);
            }
        };
        Ok(Self {
            published,
            sender: sender.clone(),
            _lifetime: Some(Arc::new(Lifetime {
                sender,
                thread: Mutex::new(Some(thread)),
                stop,
            })),
            remote: None,
            saved_files: Some(saved_files),
        })
    }
    pub(crate) fn published(&self) -> Result<typeql_core::PublishedModel, String> {
        self.published
            .read()
            .map_err(|_| "Saved model is unavailable")?
            .clone()
            .ok_or_else(|| "Saved model is unavailable".into())
    }
    pub(crate) fn rebuild_begin(&self) -> Result<(), String> {
        let (send, receive) = mpsc::channel();
        self.sender
            .send(Message::RebuildBegin(send))
            .map_err(|e| e.to_string())?;
        receive.recv().map_err(|e| e.to_string())?
    }
    pub(crate) fn run_module_plan(
        &self,
        root: ModulePath,
        check: impl Fn() -> Result<(), crate::saved::RequestFailure>,
        mut execute: impl FnMut(ModuleStep) -> Result<ModuleCompletion, crate::saved::RequestFailure>,
    ) -> Result<(), crate::saved::RequestFailure> {
        let wait = |receive: mpsc::Receiver<Result<(ModulePlan, ModuleStep), RequestFailure>>| loop {
            check()?;
            match receive.recv_timeout(std::time::Duration::from_millis(2)) {
                Ok(result) => break result,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(error) => break Err(error.to_string().into()),
            }
        };
        let (send, receive) = mpsc::channel();
        self.sender
            .send(Message::PlanModules(root, send))
            .map_err(|e| e.to_string())?;
        let (mut plan, mut step) = wait(receive)?;
        while !matches!(step, ModuleStep::Complete) {
            check()?;
            let outcome = execute(step)?;
            let (send, receive) = mpsc::channel();
            self.sender
                .send(Message::ModuleFinished(plan, outcome, send))
                .map_err(|e| e.to_string())?;
            (plan, step) = wait(receive)?;
        }
        Ok(())
    }
    pub(crate) fn rebuild_finish(
        &self,
        success: bool,
        pending: BTreeMap<String, Option<String>>,
    ) -> Result<RebuildOutcome, String> {
        let (send, receive) = mpsc::channel();
        self.sender
            .send(Message::RebuildFinish(success, pending, send))
            .map_err(|e| e.to_string())?;
        receive.recv().map_err(|e| e.to_string())?
    }
    #[cfg(test)]
    pub(crate) fn check_spec_references(
        &self,
        session: u64,
        references: Vec<String>,
    ) -> Result<(), CoreError> {
        let (send, receive) = mpsc::channel();
        self.sender
            .send(Message::CheckSpecReferences(session, references, send))
            .map_err(|error| CoreError::Internal(error.to_string()))?;
        receive
            .recv()
            .map_err(|error| CoreError::Internal(error.to_string()))?
    }
    pub fn connect(&self) -> Result<Endpoint, String> {
        self.connect_cancellable(|| false).map_err(String::from)
    }
    pub(crate) fn connect_cancellable(
        &self,
        cancel: impl Fn() -> bool,
    ) -> Result<Endpoint, RequestFailure> {
        if let Some(remote) = &self.remote {
            if cancel() {
                return Err(RequestFailure::cancelled());
            }
            return remote.endpoint_cancellable(cancel);
        }
        let (send, receive) = mpsc::channel();
        self.sender
            .send(Message::Connect(send))
            .map_err(|e| e.to_string())?;
        let deadline = Instant::now() + std::time::Duration::from_secs(30);
        loop {
            if cancel() {
                return Err(RequestFailure::cancelled());
            }
            if Instant::now() >= deadline {
                return Err("engine connection timed out".into());
            }
            match receive.recv_timeout(std::time::Duration::from_millis(2)) {
                Ok(result) => return result.map_err(RequestFailure::from),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(e) => return Err(e.to_string().into()),
            }
        }
    }
    pub fn bind(
        &self,
        session: u64,
        builder: bool,
    ) -> mpsc::Receiver<Result<EngineBinding, String>> {
        let (send, receive) = mpsc::channel();
        let _ = self.sender.send(Message::Bind(session, builder, send));
        receive
    }
    pub(crate) fn environment_projection(&self, environment: &Value) -> Result<Value, String> {
        use sha2::{Digest, Sha256};
        if environment["hashes"].is_object() && !environment["provider"].is_object() {
            return Ok(environment.clone());
        }
        let names = self.environment_names()?;
        let mut hashes = serde_json::Map::new();
        for name in &names {
            let name = name.as_str();
            if matches!(
                name,
                "TYPEQL_ROOT"
                    | "TYPEQL_LIBRARY_ROOT"
                    | "TYPEQL_PROJECT_MODULE"
                    | "TYPEQL_LSP_BIN"
                    | "TYPEQL_STORE_FILE"
            ) {
                continue;
            }
            let value =
                crate::input_provider::value(environment.as_object().map(|_| environment), name)?;
            hashes.insert(
                name.into(),
                json!(value.map(|s| format!("{:x}", Sha256::digest(s.as_bytes())))),
            );
        }
        Ok(json!({"hashes":hashes}))
    }
    pub(crate) fn environment_names(&self) -> Result<BTreeSet<String>, String> {
        if let Some(remote) = &self.remote {
            return serde_json::from_value(remote.call("environment_names", Value::Null)?)
                .map_err(|error| error.to_string());
        }
        let (send, receive) = mpsc::channel();
        self.sender
            .send(Message::EnvironmentNames(send))
            .map_err(|e| e.to_string())?;
        receive.recv().map_err(|e| e.to_string())?
    }
    pub fn bind_script(&self, session: u64) -> Result<u64, String> {
        self.bind_script_environment(session, json!(std::env::vars().collect::<BTreeMap<_, _>>()))
    }
    pub fn bind_script_environment(&self, session: u64, environment: Value) -> Result<u64, String> {
        if let Some(remote) = &self.remote {
            let environment = self.environment_projection(&environment)?;
            return remote
                .call(
                    "script",
                    json!({"session":session,"environment":environment}),
                )?
                .as_u64()
                .ok_or_else(|| "Invalid script context".into());
        }
        self.bind_script_context(session, environment)
    }
    pub(crate) fn bind_script_context(
        &self,
        session: u64,
        environment: Value,
    ) -> Result<u64, String> {
        let (send, receive) = mpsc::channel();
        self.sender
            .send(Message::Script(
                session,
                ScriptEnvironment::from(environment),
                send,
            ))
            .map_err(|e| e.to_string())?;
        receive.recv().map_err(|e| e.to_string())?
    }
    pub fn disconnect(&self, session: u64) {
        if let Some(remote) = &self.remote {
            let _ = remote.call("disconnect", json!({"session":session}));
            return;
        }
        let (send, receive) = mpsc::channel();
        if self.sender.send(Message::Quiesce(session, send)).is_ok() {
            let _ = receive.recv();
        }
    }
    pub(crate) fn disconnect_async(&self, session: u64) {
        if let Some(remote) = &self.remote {
            let _ = remote.open("disconnect", json!({"session":session}));
        } else {
            let (send, _) = mpsc::channel();
            let _ = self.sender.send(Message::Quiesce(session, send));
        }
    }
    pub fn refresh(&self, workspace: Workspace) -> mpsc::Receiver<Result<(), RequestFailure>> {
        let (send, receive) = mpsc::channel();
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            match crate::inputs::Snapshot::scan(
                &workspace.root,
                Some(&workspace.library),
                &[],
                None,
                &[],
            ) {
                Ok(snapshot) => {
                    let _ = sender.send(Message::Refresh(workspace, snapshot, send));
                }
                Err(error) => {
                    let _ = send.send(Err(error.into()));
                }
            }
        });
        receive
    }
    pub fn stats(&self) -> Result<Value, String> {
        if let Some(remote) = &self.remote {
            return remote.call("stats", Value::Null);
        }
        let (send, receive) = mpsc::channel();
        self.sender
            .send(Message::Stats(send))
            .map_err(|e| e.to_string())?;
        receive
            .recv_timeout(std::time::Duration::from_secs(3))
            .map_err(|e| e.to_string())?
    }
}

struct OwnedEngine {
    engine: Engine,
    owner: Option<u64>,
    retired: bool,
    executor_session: Option<u64>,
}
struct Session {
    engine: Option<u64>,
    builder: bool,
    script: bool,
    handshake: bool,
    aborted: bool,
    cancel: Arc<std::sync::atomic::AtomicBool>,
}
impl Session {
    fn saved_script(&self) -> bool {
        self.script && self.engine == Some(1)
    }
}
enum ScriptEnvironment {
    Inherited,
    Values(HashMap<String, String>),
    Hashes(HashMap<String, Option<String>>),
}

impl From<Value> for ScriptEnvironment {
    fn from(environment: Value) -> Self {
        if let Some(hashes) = environment["hashes"].as_object() {
            return Self::Hashes(
                hashes
                    .iter()
                    .map(|(name, value)| (name.clone(), value.as_str().map(str::to_owned)))
                    .collect(),
            );
        }
        let Value::Object(values) = environment else {
            return Self::Inherited;
        };
        Self::Values(
            values
                .into_iter()
                .filter_map(|(name, value)| Some((name, value.as_str()?.to_owned())))
                .collect(),
        )
    }
}

struct IncomingCall {
    session: u64,
    engine: u64,
    notification: bool,
    label: String,
    request: Result<IncomingRequest, CoreError>,
}

enum IncomingRequest {
    Transport(TransportRequest),
    Lua(LuaRequest),
}

#[derive(serde::Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
enum TransportRequest {
    Handshake {
        version: u32,
        engine_hash: String,
    },
    ModuleExecuting {
        name: String,
        #[serde(rename = "path")]
        _path: Option<String>,
    },
    ModuleFinished {
        name: String,
        success: Option<bool>,
        failure: Option<ModuleExecutionFailure>,
    },
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ModuleExecutionFailure {
    path: String,
    message: String,
}

impl From<Call> for IncomingCall {
    fn from(call: Call) -> Self {
        let Call {
            session,
            engine,
            notification,
            mut call,
        } = call;
        let label = format!(
            "{}:{}",
            call["operation"].as_str().unwrap_or(""),
            call["method"].as_str().unwrap_or("")
        );
        let request = if call["operation"] == "transport" {
            call.as_object_mut().unwrap().remove("operation");
            serde_json::from_value(call).map(IncomingRequest::Transport)
        } else {
            serde_json::from_value(call).map(IncomingRequest::Lua)
        }
        .map_err(|error| CoreError::Invalid(error.to_string()));
        Self {
            session,
            engine,
            notification,
            label,
            request,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RebuildOutcome {
    pub(crate) storage: typeql_core::StorageStats,
    pub(crate) modules: Vec<String>,
    pub(crate) memo_hits: u64,
    pub(crate) committed: bool,
    pub(crate) error: Option<CoreError>,
}

struct Batch {
    session: u64,
    calls: VecDeque<IncomingCall>,
    replies: Vec<Reply>,
    answer: tokio::sync::oneshot::Sender<Vec<Reply>>,
}
struct State {
    published: Published,
    model_inputs: Option<Value>,
    workspace: Workspace,
    engines: HashMap<u64, OwnedEngine>,
    sessions: HashMap<u64, Session>,
    pending: VecDeque<Batch>,
    bindings: VecDeque<(u64, bool, Answer<EngineBinding>)>,
    sequence: u64,
    calls: u64,
    aborts: u64,
    commits: u64,
    methods: BTreeMap<String, (u64, u64)>,
    engine_hash: String,
    snapshot: crate::inputs::Snapshot,
    refreshes: VecDeque<(
        Workspace,
        crate::inputs::Snapshot,
        Answer<(), RequestFailure>,
    )>,
    scripts: VecDeque<(u64, ScriptEnvironment, Answer<u64>)>,
    rebuilding: bool,
    rebuild_failure: Option<CoreError>,
    rebuild_modules: Vec<String>,
    name_scopes: Vec<(String, bool)>,
    rebuild_memo_hits: u64,
}
impl State {
    fn script(&mut self, session: u64, environment: ScriptEnvironment) -> Result<u64, String> {
        if !self.sessions.contains_key(&session) {
            return Err("Client context closed".into());
        }
        if self.workspace.store_path() != std::path::Path::new(":memory:") {
            let mut inputs = self.inputs();
            Self::client_environment(&mut inputs, &environment);
            inputs
                .environment
                .insert("TYPEQL_ENGINE_SESSION".into(), session.to_string());
            inputs
                .environment
                .insert("TYPEQL_ENGINE_ID".into(), "1".into());
            let engine = self.engines.get_mut(&1).unwrap();
            engine
                .engine
                .configure_snapshot(inputs, self.snapshot.clone())
                .map_err(|e| e.to_string())?;
            engine.executor_session = Some(session);
            engine
                .engine
                .command(Transaction::Begin)
                .map_err(|e| e.to_string())?;
            engine.owner = Some(session);
            let entry = self.sessions.get_mut(&session).unwrap();
            entry.engine = Some(1);
            entry.script = true;
            return Ok(1);
        }
        let mut engine = Engine::memory().map_err(|e| e.to_string())?;
        let mut inputs = self.inputs();
        Self::client_environment(&mut inputs, &environment);
        inputs
            .environment
            .insert("TYPEQL_ENGINE_SESSION".into(), session.to_string());
        inputs
            .environment
            .insert("TYPEQL_ENGINE_ID".into(), (self.sequence + 1).to_string());
        engine
            .configure_snapshot(inputs, self.snapshot.clone())
            .map_err(|e| e.to_string())?;
        self.sequence += 1;
        let id = self.sequence;
        self.engines.insert(
            id,
            OwnedEngine {
                engine,
                owner: None,
                retired: true,
                executor_session: None,
            },
        );
        let entry = self.sessions.get_mut(&session).unwrap();
        entry.engine = Some(id);
        entry.script = true;
        Ok(id)
    }
    fn inputs(&self) -> EngineInputs {
        let mut inputs = EngineInputs {
            root: self.workspace.root.clone(),
            library: Some(self.workspace.library.clone()),
            artifacts: Vec::new(),
            engine_hash: self.engine_hash.clone(),
            environment: std::env::vars().collect(),
            ..Default::default()
        };
        if let (Some(source), Some(saved)) = (&self.model_inputs, self.engines.get(&1)) {
            if let Ok(names) = saved.engine.environment_names() {
                use sha2::{Digest, Sha256};
                for name in names {
                    if matches!(
                        name.as_str(),
                        "TYPEQL_ROOT"
                            | "TYPEQL_LIBRARY_ROOT"
                            | "TYPEQL_PROJECT_MODULE"
                            | "TYPEQL_LSP_BIN"
                            | "TYPEQL_STORE_FILE"
                    ) {
                        continue;
                    }
                    if let Ok(value) = crate::input_provider::value(Some(&source), &name) {
                        inputs.environment_hashes.insert(
                            name,
                            value.map(|v| format!("{:x}", Sha256::digest(v.as_bytes()))),
                        );
                    }
                }
            }
        }
        // These values must describe the embedded project, not the LSP's cwd.
        inputs.environment.insert(
            "TYPEQL_PROJECT_MODULE".into(),
            self.workspace.entrypoint.clone(),
        );
        for (name, value) in [
            ("TYPEQL_ROOT", &self.workspace.root),
            ("PWD", &self.workspace.root),
            ("TYPEQL_LIBRARY_ROOT", &self.workspace.library),
        ] {
            inputs
                .environment
                .insert(name.into(), crate::platform::normalized(value));
        }
        inputs.environment.insert(
            "TYPEQL_STORE_FILE".into(),
            crate::platform::normalized(&self.workspace.store_path()),
        );
        inputs.environment.insert(
            "TYPEQL_LSP_BIN".into(),
            crate::platform::normalized(&self.workspace.syntax_helper_path()),
        );
        inputs
    }
    fn client_environment(inputs: &mut EngineInputs, environment: &ScriptEnvironment) {
        if let ScriptEnvironment::Hashes(hashes) = environment {
            inputs.environment_hashes.clone_from(hashes);
            inputs.environment.retain(|name, _| {
                matches!(
                    name.as_str(),
                    "TYPEQL_ROOT"
                        | "TYPEQL_LIBRARY_ROOT"
                        | "TYPEQL_PROJECT_MODULE"
                        | "TYPEQL_LSP_BIN"
                        | "TYPEQL_STORE_FILE"
                        | "PWD"
                )
            });
            return;
        }
        if let ScriptEnvironment::Values(environment) = environment {
            let configured = std::mem::take(&mut inputs.environment);
            inputs.environment.clone_from(environment);
            for name in [
                "TYPEQL_ROOT",
                "TYPEQL_LIBRARY_ROOT",
                "TYPEQL_PROJECT_MODULE",
                "TYPEQL_LSP_BIN",
                "TYPEQL_STORE_FILE",
            ] {
                if let Some(value) = configured.get(name) {
                    inputs.environment.insert(name.into(), value.clone());
                }
            }
        }
    }
    fn saved_available(&self) -> bool {
        self.engines[&1].owner.is_none() && !self.sessions.values().any(Session::saved_script)
    }
    fn script_available(&self) -> bool {
        self.saved_available() && !self.rebuilding
    }
    fn new(workspace: Workspace, model_inputs: Option<Value>) -> Result<Self, CoreError> {
        let snapshot = crate::inputs::Snapshot {
            root: workspace.root.clone(),
            library: Some(workspace.library.clone()),
            files: Default::default(),
            tree_hash: String::new(),
            layout_hash: String::new(),
            content_reads: 0,
        };
        let engine_hash = typeql_core::ENGINE_HASH.to_owned();
        let saved = Engine::open(workspace.store_path())?;
        let mut state = Self {
            published: Default::default(),
            model_inputs,
            workspace,
            engines: HashMap::new(),
            sessions: HashMap::new(),
            pending: VecDeque::new(),
            bindings: VecDeque::new(),
            sequence: 1,
            calls: 0,
            aborts: 0,
            commits: 0,
            methods: BTreeMap::new(),
            engine_hash,
            snapshot,
            refreshes: VecDeque::new(),
            scripts: VecDeque::new(),
            rebuilding: false,
            rebuild_failure: None,
            rebuild_modules: Vec::new(),
            name_scopes: Vec::new(),
            rebuild_memo_hits: 0,
        };

        state.engines.insert(
            1,
            OwnedEngine {
                engine: saved,
                owner: None,
                retired: false,
                executor_session: None,
            },
        );
        Ok(state)
    }
    fn connect(&mut self, sender: channel::UnboundedSender<Message>) -> Result<Endpoint, String> {
        self.sequence += 1;
        let session = self.sequence;
        self.sessions.insert(
            session,
            Session {
                engine: None,
                builder: false,
                script: false,
                handshake: false,
                aborted: false,
                cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            },
        );
        #[cfg(unix)]
        {
            let (server, stream) =
                std::os::unix::net::UnixStream::pair().map_err(|e| e.to_string())?;
            server.set_nonblocking(true).map_err(|e| e.to_string())?;
            let server = tokio::net::UnixStream::from_std(server).map_err(|e| e.to_string())?;
            tokio::task::spawn_local(connection(server, session, sender));
            Ok(Endpoint { session, stream })
        }
        #[cfg(windows)]
        {
            let pipe = format!(r"\\.\pipe\typeql-engine-{}", uuid::Uuid::new_v4());
            let server = private_pipe(&pipe)?;
            tokio::task::spawn_local(async move {
                if tokio::time::timeout(std::time::Duration::from_secs(30), server.connect())
                    .await
                    .is_ok_and(|r| r.is_ok())
                {
                    connection(server, session, sender).await;
                } else {
                    let _ = sender.send(Message::Disconnect(session));
                }
            });
            Ok(Endpoint { session, pipe })
        }
    }
    fn disconnect(&mut self, session: u64) {
        if let Some(entry) = self.sessions.remove(&session) {
            entry
                .cancel
                .store(true, std::sync::atomic::Ordering::Release);
        }
        for engine in self.engines.values_mut() {
            if engine.owner == Some(session) {
                if self.rebuilding {
                    self.rebuild_failure.get_or_insert_with(|| {
                        CoreError::Internal("Lua builder disconnected during saved rebuild".into())
                    });
                } else {
                    let _ = engine.engine.command(Transaction::Abort);
                }
                engine.owner = None;
                self.aborts += 1;
            }
        }
        self.pending.retain(|batch| batch.session != session);
        self.bindings.retain(|binding| binding.0 != session);
        self.scripts.retain(|script| script.0 != session);
        self.collect();
    }
    fn collect(&mut self) {
        self.engines.retain(|id, e| {
            *id == 1
                || !e.retired
                || e.owner.is_some()
                || self.sessions.values().any(|s| s.engine == Some(*id))
        });
    }
    fn bind_engine(&mut self, session: u64, builder: bool, answer: Answer<EngineBinding>) {
        let result = (|| {
            if !self.sessions.contains_key(&session) {
                return Err("engine session disconnected".into());
            }
            let entry = self.sessions.get_mut(&session).unwrap();
            entry.engine = Some(1);
            entry.builder = builder;
            let saved = self.engines.get_mut(&1).unwrap();
            let reset = saved.executor_session != Some(session);
            if reset {
                saved.executor_session = Some(session);
            }
            Ok(EngineBinding { engine: 1, reset })
        })();
        let _ = answer.send(result);
    }
    fn rebuild_begin(&mut self) -> Result<(), CoreError> {
        if self.rebuilding {
            return Err("rebuild already active".into());
        }
        self.engines
            .get_mut(&1)
            .unwrap()
            .engine
            .command(Transaction::Begin)?;
        self.engines.get(&1).unwrap().engine.saved_rebuild(true);
        self.name_scopes.clear();
        self.rebuilding = true;
        self.rebuild_failure = None;
        self.rebuild_modules.clear();
        self.rebuild_memo_hits = 0;
        Ok(())
    }

    fn rebuild_step<T>(
        &mut self,
        step: impl FnOnce(&Engine) -> Result<T, CoreError>,
    ) -> Result<T, CoreError> {
        if let Some(error) = &self.rebuild_failure {
            return Err(error.clone());
        }
        crate::saved::catch_request_panic("Semantic engine", || step(&self.engines[&1].engine))
            .unwrap_or_else(|failure| {
                let error = CoreError::Internal(failure.message);
                self.rebuild_failure = Some(error.clone());
                Err(error)
            })
    }

    fn rebuild_finish(
        &mut self,
        success: bool,
        pending: BTreeMap<String, Option<String>>,
    ) -> Result<RebuildOutcome, CoreError> {
        let saved = self.engines.get_mut(&1).unwrap();
        let finish_error = self.rebuild_failure.take().or_else(|| {
            if success {
                crate::saved::catch_request_panic("Semantic engine", || {
                    saved.engine.saved_names_finish()?;
                    saved.engine.complete_saved(&pending).map(|_| ())
                })
                .unwrap_or_else(|failure| Err(CoreError::Internal(failure.message)))
                .err()
            } else {
                None
            }
        });
        saved.engine.saved_names_end();
        self.name_scopes.clear();
        let attempted = saved.engine.storage_stats();
        let committed = success && finish_error.is_none() && attempted.is_ok();
        let command = if committed {
            Transaction::Commit
        } else {
            Transaction::Abort
        };
        let result = saved.engine.command(command);
        self.rebuilding = false;
        saved.owner = None;
        saved.engine.saved_rebuild(true);
        if !committed || result.is_err() {
            saved.executor_session = None;
        }
        if result.is_err() {
            let _ = saved.engine.command(Transaction::Abort);
        }
        let attempted = attempted?;
        result?;
        let storage = if committed {
            *self.published.write().unwrap() = Some(saved.engine.published()?);
            saved.engine.storage_stats()?
        } else {
            attempted
        };
        Ok(RebuildOutcome {
            storage,
            modules: std::mem::take(&mut self.rebuild_modules),
            memo_hits: self.rebuild_memo_hits,
            committed,
            error: finish_error,
        })
    }
    fn refresh(
        &mut self,
        workspace: Workspace,
        snapshot: crate::inputs::Snapshot,
    ) -> Result<(), CoreError> {
        let workspace = normalized_workspace(workspace);
        if workspace.root != self.workspace.root {
            return Err("Project root changed; restart TypeQL".into());
        }
        workspace.verify().map_err(CoreError::Invalid)?;
        self.workspace = workspace;
        self.snapshot = snapshot;
        let inputs = self.inputs();
        let snapshot = self.snapshot.clone();
        if self.rebuilding {
            self.engines[&1]
                .engine
                .saved_names_begin(&self.workspace.entrypoint)?;
            self.engines
                .get_mut(&1)
                .unwrap()
                .engine
                .configure_rebuild(inputs, snapshot)?;
            self.name_scopes = vec![(self.workspace.entrypoint.clone(), true)];
        } else {
            self.engines
                .get_mut(&1)
                .unwrap()
                .engine
                .configure_snapshot(inputs, snapshot)?;
        }
        if !self.rebuilding {
            *self.published.write().unwrap() = Some(self.engines[&1].engine.published()?);
        }
        Ok(())
    }
    fn runnable(&self) -> bool {
        self.saved_available() && (!self.refreshes.is_empty() || !self.bindings.is_empty())
            || self.script_available() && !self.scripts.is_empty()
            || self.pending.iter().any(|batch| {
                batch.answer.is_closed()
                    || batch.calls.front().is_some_and(|call| {
                        self.engines
                            .get(&call.engine)
                            .and_then(|engine| engine.owner)
                            .is_none_or(|owner| owner == batch.session)
                    })
            })
    }
    fn drive(&mut self) {
        // Waiting frames stay in the actor. The socket reader can still report EOF.
        let mut progress = true;
        let started = Instant::now();
        let mut budget = 64;
        while progress && budget > 0 && started.elapsed() < std::time::Duration::from_millis(3) {
            progress = false;
            if self.saved_available() {
                if let Some((workspace, snapshot, answer)) = self.refreshes.pop_front() {
                    let result = crate::saved::catch_request_panic("Semantic engine", || {
                        self.refresh(workspace, snapshot)
                    })
                    .unwrap_or_else(|failure| {
                        let error = CoreError::Internal(failure.message);
                        if self.rebuilding {
                            self.rebuild_failure = Some(error.clone());
                        }
                        Err(error)
                    });
                    let _ = answer.send(result.map_err(RequestFailure::from));
                    progress = true;
                }
            }
            if self.script_available() {
                if let Some((session, environment, answer)) = self.scripts.pop_front() {
                    let result = self.script(session, environment);
                    let _ = answer.send(result);
                    progress = true;
                }
            }
            for _ in 0..self.bindings.len() {
                if started.elapsed() >= std::time::Duration::from_millis(3) {
                    break;
                }
                let (session, builder, answer) = self.bindings.pop_front().unwrap();
                if !self.saved_available() {
                    self.bindings.push_back((session, builder, answer));
                    continue;
                }
                self.bind_engine(session, builder, answer);
                progress = true;
            }
            for _ in 0..self.pending.len() {
                if budget == 0 || started.elapsed() >= std::time::Duration::from_millis(3) {
                    break;
                }
                let mut batch = self.pending.pop_front().unwrap();
                if batch.answer.is_closed() {
                    self.disconnect(batch.session);
                    continue;
                }
                let mut quantum = 16;
                while let Some(call) = batch.calls.front() {
                    if quantum == 0
                        || budget == 0
                        || started.elapsed() >= std::time::Duration::from_millis(3)
                    {
                        break;
                    }
                    let owner = self.engines.get(&call.engine).and_then(|e| e.owner);
                    if owner.is_some_and(|owner| owner != batch.session) {
                        break;
                    }
                    let call = batch.calls.pop_front().unwrap();
                    let reply = self.dispatch(batch.session, call);
                    budget -= 1;
                    quantum -= 1;
                    batch.replies.push(reply);
                    progress = true;
                }
                if batch.calls.is_empty() {
                    let _ = batch.answer.send(batch.replies);
                } else {
                    self.pending.push_back(batch);
                }
            }
        }
        self.collect();
    }
    fn dispatch(&mut self, session: u64, packet: IncomingCall) -> Reply {
        let start = Instant::now();
        self.calls += 1;
        let engine = packet.engine;
        let bound = self.sessions.get(&session).filter(|entry| {
            packet.session == session && entry.handshake && entry.engine == Some(engine)
        });
        let measured = self.rebuilding && engine == 1 && bound.is_some_and(|entry| entry.builder);
        let record_failure = packet.notification
            && if self.rebuilding && engine == 1 {
                measured
            } else {
                bound.is_some()
            };
        let trace = std::env::var_os("TYPEQL_STORAGE_TRACE").is_some();
        let IncomingCall {
            session: claimed,
            label,
            request,
            ..
        } = packet;
        let result = if claimed == session {
            crate::saved::catch_request_panic("Semantic engine", || {
                self.execute(session, engine, request, measured)
            })
            .unwrap_or_else(|failure| {
                let error = CoreError::Internal(failure.message);
                if self.rebuilding && engine == 1 {
                    self.rebuild_failure = Some(error.clone());
                } else if let Some(engine) = self.engines.get_mut(&engine) {
                    if engine.owner == Some(session) {
                        let _ = engine.engine.command(Transaction::Abort);
                        engine.owner = None;
                        engine.executor_session = None;
                        self.aborts += 1;
                    }
                }
                Err(error)
            })
        } else {
            Err("engine session mismatch".into())
        };
        let ns = start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        if trace && ns >= 100_000_000 {
            eprintln!("typeql-call: engine={engine} method={label} elapsed_ns={ns}");
        }
        let entry = self.methods.entry(label).or_default();
        entry.0 += 1;
        entry.1 += ns;
        match result {
            Ok(value) => Reply::value(value, ns),
            Err(error) => {
                // The connection discards replies to notifications. Retain the
                // failure so the active command cannot publish a partial result.
                if record_failure {
                    if let Some(engine) = self.engines.get(&engine) {
                        engine.engine.notification_failed(error.clone());
                    }
                }
                if packet.notification && measured {
                    self.rebuild_failure.get_or_insert_with(|| error.clone());
                }
                Reply::failure(error.code(), error.to_string(), ns)
            }
        }
    }

    fn execute(
        &mut self,
        session: u64,
        engine_id: u64,
        incoming: Result<IncomingRequest, CoreError>,
        measured: bool,
    ) -> Result<Value, CoreError> {
        let entry = self
            .sessions
            .get_mut(&session)
            .ok_or("engine session disconnected")?;
        if let Ok(IncomingRequest::Transport(TransportRequest::Handshake {
            version,
            engine_hash,
        })) = &incoming
        {
            if *version != VERSION || engine_hash != typeql_core::ENGINE_HASH {
                return Err("incompatible engine transport version".into());
            }
            entry.handshake = true;
            return Ok(json!({"version": VERSION}));
        }
        if !entry.handshake || entry.engine != Some(engine_id) {
            return Err("unbound engine session".into());
        }
        if let Ok(IncomingRequest::Transport(request)) = incoming {
            let builder = entry.builder;
            return self.declaration_scope(builder, request);
        }
        // A nested require must not start another Lua module in the failed wave.
        if measured
            && matches!(
                incoming,
                Ok(IncomingRequest::Lua(LuaRequest::Storage(
                    StorageRequest::ModuleGet { .. }
                )))
            )
        {
            if let Some(error) = &self.rebuild_failure {
                return Err(error.clone());
            }
        }
        let transaction = match &incoming {
            Ok(IncomingRequest::Lua(LuaRequest::Storage(request))) => match request {
                StorageRequest::Begin { script_path } => {
                    Some((Transaction::Begin, script_path.as_deref()))
                }
                StorageRequest::Commit {} => Some((Transaction::Commit, None)),
                StorageRequest::Abort {} => Some((Transaction::Abort, None)),
                _ => None,
            },
            _ => None,
        };
        if entry.aborted
            && !transaction.is_some_and(|(command, _)| {
                matches!(command, Transaction::Begin | Transaction::Abort)
            })
        {
            return Err("session was aborted; explicit begin required".into());
        }
        if transaction.is_some_and(|(command, _)| command == Transaction::Begin) {
            entry.aborted = false;
        }
        let engine = self.engines.get_mut(&engine_id).ok_or("unknown engine")?;
        if engine.owner.is_none() && engine.executor_session != Some(session) {
            engine.executor_session = Some(session);
        }
        if let Some((command, script)) = transaction {
            if script.is_some() && !entry.script {
                return Err("script execution context requires a script session".into());
            }
            if engine_id == 1 && self.rebuilding {
                match command {
                    Transaction::Begin => engine.owner = Some(session),
                    Transaction::Commit => {
                        engine.owner = None;
                    }
                    Transaction::Abort => {
                        engine.engine.abort_unit_names();
                        entry.aborted = true;
                        engine.owner = None;
                    }
                }
                return if command == Transaction::Begin {
                    wire_value(engine.engine.namespace_callables()?)
                } else {
                    Ok(Value::Bool(true))
                };
            }
            // A disk script owns its configured snapshot from binding onward.
            if command == Transaction::Begin && entry.script && engine.owner == Some(session) {
                if let Some(path) = script {
                    engine.engine.script_module_begin(path)?;
                }
                return wire_value(engine.engine.namespace_callables()?);
            }
            if command == Transaction::Commit && engine.owner != Some(session) {
                return Err("command belongs to another session".into());
            }
            if command == Transaction::Abort && engine.owner.is_none() {
                entry.aborted = true;
                return Ok(Value::Bool(true));
            }
            let result = engine.engine.command(command).and_then(|()| {
                if let Some(path) = script {
                    engine.engine.script_module_begin(path)?;
                }
                Ok(())
            });
            if command == Transaction::Begin {
                if result.is_ok() {
                    engine.owner = Some(session);
                }
            } else {
                if result.is_err() {
                    let _ = engine.engine.command(Transaction::Abort);
                }
                engine.owner = None;
                entry.aborted = command == Transaction::Abort || result.is_err();
                engine.engine.saved_names_end();
                if command == Transaction::Commit && result.is_ok() {
                    self.commits += 1;
                    *self.published.write().unwrap() = Some(engine.engine.published()?);
                } else {
                    self.aborts += 1;
                }
            }
            result?;
            return if command == Transaction::Begin {
                wire_value(engine.engine.namespace_callables()?)
            } else {
                Ok(Value::Bool(true))
            };
        }
        // Reading command counters after commit must leave that command's stats intact.
        if engine.owner.is_none()
            && matches!(
                incoming,
                Ok(IncomingRequest::Lua(LuaRequest::Storage(
                    StorageRequest::Stats {}
                )))
            )
        {
            return wire_value(engine.engine.storage_stats()?);
        }
        if engine.owner != Some(session) {
            return Err("explicit begin required".into());
        }
        match incoming {
            Ok(IncomingRequest::Lua(request)) => {
                let response = engine.engine.execute(request)?;
                if measured && matches!(response, LuaResponse::CallMemo(CallMemo::Hit { .. })) {
                    self.rebuild_memo_hits += 1;
                }
                wire_value(response)
            }
            Ok(IncomingRequest::Transport(_)) => unreachable!("transport handled at ingress"),
            Err(error) => Err(error),
        }
    }

    fn declaration_scope(
        &mut self,
        builder: bool,
        request: TransportRequest,
    ) -> Result<Value, CoreError> {
        if !builder || !self.rebuilding {
            return Err("declaration execution outside saved rebuild".into());
        }
        match request {
            TransportRequest::ModuleExecuting { name, .. } => {
                self.enter_declaration_scope(name, false)?
            }
            TransportRequest::ModuleFinished {
                name,
                success,
                failure,
            } => {
                self.leave_declaration_scope(Some(&name), success)?;
                if let Some(failure) = failure {
                    self.engines[&1].engine.record_module_failure(
                        ModulePath {
                            name,
                            path: failure.path,
                        },
                        failure.message,
                        None,
                    )?;
                }
            }
            TransportRequest::Handshake { .. } => unreachable!("handshake handled before binding"),
        }
        Ok(Value::Bool(true))
    }

    fn enter_declaration_scope(&mut self, name: String, factory: bool) -> Result<(), CoreError> {
        if !factory {
            self.rebuild_modules.push(name.clone());
        }
        self.engines[&1]
            .engine
            .saved_name_scope(&name, factory, true)?;
        self.name_scopes.push((name, factory));
        Ok(())
    }

    fn leave_declaration_scope(
        &mut self,
        name: Option<&str>,
        success: Option<bool>,
    ) -> Result<(), CoreError> {
        let factory = name.is_none();
        let owner = self
            .name_scopes
            .last()
            .filter(|owner| {
                self.name_scopes.len() > 1
                    && owner.1 == factory
                    && name.is_none_or(|name| name == owner.0)
            })
            .cloned()
            .ok_or("unbalanced declaration execution")?;
        self.name_scopes.pop();
        let engine = &self.engines[&1].engine;
        if success == Some(false) {
            engine.saved_name_failure(&owner.0, owner.1)?;
        } else {
            engine.saved_name_scope_finish(&owner.0, owner.1)?;
        }
        let previous = self
            .name_scopes
            .last()
            .ok_or("missing saved declaration owner")?;
        engine.saved_name_scope(&previous.0, previous.1, false)
    }

    fn stats(&self) -> Value {
        json!({"calls":self.calls,"commits":self.commits,"aborts":self.aborts,"sessions":self.sessions.len(),"engines":self.engines.len(),"methods":self.methods})
    }
    fn shutdown(&mut self) {
        self.published.write().unwrap().take();
        let sessions: Vec<_> = self.sessions.keys().copied().collect();
        for session in sessions {
            self.disconnect(session);
        }
        self.engines.clear();
    }
}
#[cfg(windows)]
fn private_pipe(path: &str) -> Result<tokio::net::windows::named_pipe::NamedPipeServer, String> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            SECURITY_ATTRIBUTES,
        },
    };
    // OWNER RIGHTS grants access only to the pipe owner. No default Everyone ACE.
    let sddl = "D:P(A;;GA;;;OW)"
        .encode_utf16()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let mut descriptor = std::ptr::null_mut();
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        ) == 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let result = tokio::net::windows::named_pipe::ServerOptions::new()
            .first_pipe_instance(true)
            .create_with_security_attributes_raw(
                path,
                (&mut attributes as *mut SECURITY_ATTRIBUTES).cast(),
            )
            .map_err(|e| e.to_string());
        LocalFree(descriptor);
        result
    }
}
fn wire_value(value: impl serde::Serialize) -> Result<Value, CoreError> {
    serde_json::to_value(value).map_err(|error| CoreError::Internal(error.to_string()))
}

async fn frame(input: &mut (impl AsyncRead + Unpin)) -> Result<Option<Vec<Call>>, String> {
    let mut header = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        if input.read(&mut byte).await.map_err(|e| e.to_string())? == 0 {
            return if header.is_empty() {
                Ok(None)
            } else {
                Err("truncated engine header".into())
            };
        }
        header.push(byte[0]);
        if header.len() > 8192 {
            return Err("engine header too large".into());
        }
        if header.ends_with(b"\r\n\r\n") || header.ends_with(b"\n\n") {
            break;
        }
    }
    let text = std::str::from_utf8(&header).map_err(|e| e.to_string())?;
    let mut length = None;
    for line in text.lines() {
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("Content-Length") {
                if length.is_some() {
                    return Err("duplicate Content-Length header".into());
                }
                length = Some(value.trim().parse::<usize>().map_err(|e| e.to_string())?);
            }
        }
    }
    let length = length.ok_or("missing Content-Length header")?;
    if length > protocol::MAX_MESSAGE_BYTES {
        return Err("engine body too large".into());
    }
    let mut body = vec![0; length];
    input
        .read_exact(&mut body)
        .await
        .map_err(|e| e.to_string())?;
    engine::decode(&body).map(Some)
}
async fn connection(
    stream: impl AsyncRead + AsyncWrite + Unpin + 'static,
    session: u64,
    sender: channel::UnboundedSender<Message>,
) {
    let (input, mut output) = tokio::io::split(stream);
    let mut input = tokio::io::BufReader::new(input);
    let (responses, mut receive) =
        channel::unbounded_channel::<(Vec<bool>, tokio::sync::oneshot::Receiver<Vec<Reply>>)>();
    let (closed, mut closure) = tokio::sync::oneshot::channel();
    let writer = tokio::task::spawn_local(async move {
        while let Some((notifications, response)) = receive.recv().await {
            let Ok(response) = response.await else {
                break;
            };
            let response: Vec<_> = response
                .into_iter()
                .zip(notifications)
                .filter_map(|(reply, notification)| (!notification).then_some(reply))
                .collect();
            if response.is_empty() {
                continue;
            }
            let mut bytes = Vec::new();
            if engine::write(&mut bytes, &response).is_err() {
                bytes.clear();
                let failures: Vec<_> = response
                    .iter()
                    .map(|_| {
                        Reply::failure("resource-limit", "engine response exceeds frame limit", 0)
                    })
                    .collect();
                if engine::write(&mut bytes, &failures).is_err() {
                    break;
                }
            }
            if output.write_all(&bytes).await.is_err() {
                break;
            }
        }
        let _ = output.shutdown().await;
        let _ = closed.send(());
    });
    loop {
        let framed = tokio::select! {result=frame(&mut input)=>result,_=&mut closure=>break};
        let Ok(Some(calls)) = framed else {
            break;
        };
        let (answer, result) = tokio::sync::oneshot::channel();
        let notifications = calls.iter().map(|call| call.notification).collect();
        if sender
            .send(Message::Batch(
                session,
                calls.into_iter().map(IncomingCall::from).collect(),
                answer,
            ))
            .is_err()
            || responses.send((notifications, result)).is_err()
        {
            break;
        }
    }
    let _ = sender.send(Message::Disconnect(session));
    writer.abort();
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{io::BufReader, os::unix::net::UnixStream, time::Duration};
    struct Client {
        session: u64,
        engine: u64,
        input: BufReader<UnixStream>,
        output: UnixStream,
    }
    impl Client {
        fn new(host: &Host) -> Self {
            Self::bind(host, true)
        }
        fn bind(host: &Host, builder: bool) -> Self {
            let endpoint = host.connect().unwrap();
            let mut client = Self {
                session: endpoint.session,
                engine: 0,
                input: BufReader::new(endpoint.stream.try_clone().unwrap()),
                output: endpoint.stream,
            };
            let reply = client
                .call(json!({"operation":"transport","method":"handshake","version":VERSION,"engine_hash":typeql_core::ENGINE_HASH}));
            assert!(reply.ok);
            client.engine = host
                .bind(client.session, builder)
                .recv()
                .unwrap()
                .unwrap()
                .engine;
            client
        }
        fn call(&mut self, call: Value) -> Reply {
            self.batch(vec![call]).remove(0)
        }
        fn notify(&mut self, call: Value) {
            let packet = Call {
                notification: true,
                session: self.session,
                engine: self.engine,
                call,
            };
            engine::write(&mut self.output, &[packet]).unwrap();
        }
        fn batch(&mut self, calls: Vec<Value>) -> Vec<Reply> {
            let calls: Vec<_> = calls
                .into_iter()
                .map(|call| Call {
                    notification: false,
                    session: self.session,
                    engine: self.engine,
                    call,
                })
                .collect();
            engine::write(&mut self.output, &calls).unwrap();
            protocol::read_frame_with(&mut self.input, engine::decode)
                .unwrap()
                .unwrap()
        }
        fn command(&mut self, method: &str) {
            let reply = self.call(json!({"operation":"storage","method":method}));
            assert!(reply.ok, "{:?}", reply.error);
        }
    }
    fn fixture_workspace(root: PathBuf) -> Workspace {
        let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_owned();
        Workspace {
            root,
            library,
            entrypoint: "project".into(),
        }
    }
    fn fixture() -> (PathBuf, Host) {
        let root = std::env::temp_dir().join(format!("typeql-host-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let host = Host::start_owned(fixture_workspace(root.clone())).unwrap();
        (root, host)
    }
    fn save_probe(path: &std::path::Path, value: &str) -> Value {
        json!({
            "operation":"storage","method":"module_save","name":"probe","path":path,
            "output":{"kind":"Literal","value":value},
            "callables":{},"requires":[],"conservative":[]
        })
    }

    fn read_probe(path: &std::path::Path) -> Value {
        json!({"operation":"storage","method":"module_get","name":"probe","path":path})
    }

    fn probe_path(root: &std::path::Path) -> PathBuf {
        let path = root.join("probe.lua");
        std::fs::write(&path, "return true").unwrap();
        path
    }

    #[test]
    fn repeated_binding_preserves_references_but_executor_rebind_resets_them() {
        let (root, host) = fixture();
        let first = host.connect().unwrap();
        let a = host.bind(first.session, true).recv().unwrap().unwrap();
        let b = host.bind(first.session, true).recv().unwrap().unwrap();
        assert!(a.reset);
        assert!(!b.reset);
        assert_eq!(a.engine, b.engine);
        let second = host.connect().unwrap();
        assert!(
            host.bind(second.session, true)
                .recv()
                .unwrap()
                .unwrap()
                .reset
        );
        assert!(
            host.bind(first.session, true)
                .recv()
                .unwrap()
                .unwrap()
                .reset
        );
        assert!(
            !host
                .bind(first.session, true)
                .recv()
                .unwrap()
                .unwrap()
                .reset
        );
        drop(first);
        drop(second);
        drop(host);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn disconnected_writer_aborts_and_unblocks_another_session() {
        let (root, host) = fixture();
        let path = probe_path(&root);
        let mut first = Client::new(&host);
        let mut second = Client::new(&host);
        first.command("begin");
        assert!(first.call(read_probe(&path)).ok);
        assert!(first.call(save_probe(&path, "aborted")).ok);
        let read = read_probe(&path);
        let save = save_probe(&path, "committed");
        let (send, receive) = mpsc::channel();
        let waiter = std::thread::spawn(move || {
            second.command("begin");
            let result = second.call(read);
            assert!(second.call(save).ok);
            second.command("commit");
            send.send(result).unwrap();
        });
        assert!(receive.recv_timeout(Duration::from_millis(20)).is_err());
        drop(first);
        let received = receive.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(received.ok, "{:?}", received.error);
        assert!(received.value["output"].is_null(), "{}", received.value);
        waiter.join().unwrap();
        assert_eq!(host.stats().unwrap()["aborts"], 1);
        let mut third = Client::new(&host);
        third.command("begin");
        let saved = third.call(read_probe(&path));
        assert!(saved.ok, "{:?}", saved.error);
        assert_eq!(saved.value["output"]["value"], "committed");
        third.command("commit");
        drop((third, host));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn engine_planning_panic_aborts_rebuild_and_keeps_owner_available() {
        let (root, host) = fixture();
        let path = root.join("project.lua");
        std::fs::write(&path, "return true").unwrap();
        let files = host.saved_files().unwrap();
        files.record(&path, None).unwrap();
        let pending = files.pending().unwrap();
        assert!(!pending.is_empty());

        assert!(host.published().is_ok());
        host.rebuild_begin().unwrap();
        let failure = host
            .run_module_plan(
                ModulePath {
                    name: "panic-during-module-plan".into(),
                    path: crate::platform::normalized(&path),
                },
                || Ok(()),
                |_| unreachable!("module executed after planning panic"),
            )
            .unwrap_err();
        assert_eq!(failure.reason, crate::saved::FailureReason::Internal);
        assert_eq!(
            failure.message,
            "Semantic engine panicked: injected engine module planning panic"
        );
        let aborted = host.rebuild_finish(true, pending.clone()).unwrap();
        assert!(!aborted.committed);
        assert_eq!(aborted.error.unwrap().to_string(), failure.message);
        assert_eq!(files.pending().unwrap(), pending);
        assert!(host.stats().is_ok());
        assert!(host.published().is_ok());

        let workspace = fixture_workspace(root.clone());
        host.rebuild_begin().unwrap();
        host.refresh(workspace.clone()).recv().unwrap().unwrap();
        let mut worker = crate::worker::Worker::builder(host.clone());
        worker.build_model(&workspace).unwrap();
        let rebuilt = host.rebuild_finish(true, pending).unwrap();
        assert!(rebuilt.committed, "{:?}", rebuilt.error);
        assert!(files.pending().unwrap().is_empty());
        drop((worker, host));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_failed_module_notification_aborts_the_saved_rebuild() {
        let (root, host) = fixture();
        let mut client = Client::new(&host);
        let start_rebuild = || {
            host.rebuild_begin().unwrap();
            host.refresh(fixture_workspace(root.clone()))
                .recv()
                .unwrap()
                .unwrap();
        };
        start_rebuild();
        client.notify(json!({
            "operation": "transport",
            "method": "module_finished",
            "name": "missing",
            "success": true,
        }));
        client.command("stats");
        let failed = host.rebuild_finish(true, BTreeMap::new()).unwrap();
        assert!(!failed.committed);
        assert_eq!(
            failed.error.unwrap().to_string(),
            "unbalanced declaration execution"
        );
        start_rebuild();
        client.notify(json!({
            "operation": "transport",
            "method": "module_finished",
            "name": "missing",
            "success": true,
        }));
        client.command("stats"); // A transport barrier puts the failure before planning.
        let nested = client.call(read_probe(&probe_path(&root)));
        assert_eq!(
            nested.error.unwrap().message,
            "unbalanced declaration execution"
        );
        let mut executed = 0;
        let planned = host.run_module_plan(
            ModulePath {
                name: "project".into(),
                path: crate::platform::normalized(&root.join("project.lua")),
            },
            || Ok(()),
            |_| {
                executed += 1;
                Ok(ModuleCompletion::ProjectLoaded)
            },
        );
        assert_eq!(
            executed, 0,
            "the planner scheduled work after a failed notification"
        );
        assert_eq!(
            planned.unwrap_err().message,
            "unbalanced declaration execution"
        );
        assert!(
            !host
                .rebuild_finish(false, BTreeMap::new())
                .unwrap()
                .committed
        );
        let mut observer = Client::bind(&host, false);
        start_rebuild();
        observer.notify(json!({
            "operation": "transport",
            "method": "module_finished",
            "name": "missing",
            "success": true,
        }));
        observer.command("stats");
        assert!(
            host.rebuild_finish(true, BTreeMap::new())
                .unwrap()
                .committed
        );
        drop(observer);
        start_rebuild();
        assert!(
            host.rebuild_finish(true, BTreeMap::new())
                .unwrap()
                .committed
        );
        drop((client, host));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn batches_preserve_order_and_session_ownership() {
        let (root, host) = fixture();
        let path = probe_path(&root);
        let mut client = Client::new(&host);
        let replies = client.batch(vec![
            json!({"operation":"storage","method":"begin"}),
            read_probe(&path),
            save_probe(&path, "first"),
            save_probe(&path, "second"),
            json!({"operation":"storage","method":"commit"}),
        ]);
        assert!(replies.iter().all(|r| r.ok));
        assert_eq!(replies[2].value["value"], "first");
        assert_eq!(replies[3].value["value"], "second");
        client.command("begin");
        let saved = client.call(read_probe(&path));
        assert!(saved.ok, "{:?}", saved.error);
        assert_eq!(saved.value["output"]["value"], "second");
        client.command("commit");
        client.session += 100;
        let rejected = client.call(read_probe(&path));
        assert!(!rejected.ok);
        assert_eq!(rejected.error.unwrap().code, "invalid-request");
        drop((client, host));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_write_is_reported_at_its_boundary_and_rolls_back_the_callback() {
        for synchronous in [true, false] {
            let (root, host) = fixture();
            let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .to_owned();
            let workspace = Workspace {
                root: root.clone(),
                library,
                entrypoint: "project".into(),
            };
            let script = root.join("fault.lua");
            std::fs::write(&script,r#"local N=require('typeql.native')
local tq,J=require('typeql'),require('typeql.json')
local ns=tq.namespace('fault_fixture');ns.Row=tq.dimension(tq.Number)
require('typeql.runtime.declarations').flush()
local invalid=SYNCHRONOUS and {operation='storage',method='module_save',name='fault_fixture',path=debug.getinfo(1,'S').source:sub(2),
  output={kind='Symbolic',value={shape='Dimension',input='@typeql:missing-fault-fixture'}},
  callables=J.object(),requires=J.array(),conservative=J.array()} or {operation='module_graph',method='invalid-fault-fixture'}
assert(pcall(SYNCHRONOUS and N.request or N.emit,invalid)==not SYNCHRONOUS,'only synchronous writes fail at the call')
assert(pcall(N.request,{operation='storage',method='input_versions'})==not SYNCHRONOUS)
local f=assert(io.open('callback-completed','w'));f:write('yes');f:close()
    "#.replace("SYNCHRONOUS", if synchronous { "true" } else { "false" })).unwrap();
            let mut probe = Client::new(&host);
            probe.command("begin");
            assert!(
                probe
                    .call(json!({"operation":"storage","method":"input_versions"}))
                    .ok
            );
            probe.command("abort");
            drop(probe);
            let mut command = std::process::Command::new(crate::platform::worker_binary().unwrap());
            workspace.configure(&mut command);
            command
                .arg("worker")
                .arg("--run")
                .arg(&script)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::inherit());
            let status = crate::worker::run_remote_with_host(&host, &mut command).unwrap();
            assert!(!status.success());
            assert!(root.join("callback-completed").is_file());
            let mut client = Client::new(&host);
            client.command("begin");
            assert!(
                client
                    .call(json!({"operation":"storage","method":"input_versions"}))
                    .ok
            );
            let published = host.published.read().unwrap();
            let exported = published
                .as_ref()
                .unwrap()
                .inspect(typeql_core::read_model::InspectTarget::Namespace {
                    namespace: "fault_fixture".into(),
                    name: Some("Row".into()),
                })
                .unwrap();
            let exported = serde_json::to_value(exported).unwrap();
            assert_eq!(exported, json!([]));
            drop(published);
            client.command("commit");
            drop(client);
            drop(host);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn writes_and_module_reads_require_an_explicit_begin_after_connect_and_abort() {
        let (root, host) = fixture();
        let path = probe_path(&root);
        let mut c = Client::new(&host);
        assert_eq!(
            c.call(read_probe(&path)).error.unwrap().message,
            "explicit begin required"
        );
        assert_eq!(
            c.call(save_probe(&path, "before begin"))
                .error
                .unwrap()
                .message,
            "explicit begin required"
        );
        c.command("begin");
        assert!(c.call(read_probe(&path)).ok);
        assert!(c.call(save_probe(&path, "aborted")).ok);
        c.command("abort");
        assert!(!c.call(read_probe(&path)).ok);
        assert!(!c.call(json!({"operation":"storage","method":"commit"})).ok);
        c.command("begin");
        let probe = c.call(read_probe(&path));
        assert!(probe.ok, "{:?}", probe.error);
        assert!(probe.value["output"].is_null());
        c.command("commit");
        drop((c, host));
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn oversized_reply_returns_an_error_instead_of_holding_the_session() {
        let (root, host) = fixture();
        let mut c = Client::new(&host);
        let path = root.join("large.lua");
        std::fs::write(&path, "return true").unwrap();
        c.command("begin");
        assert!(
            c.call(json!({"operation":"storage","method":"file","path":path}))
                .ok
        );
        let output = "x".repeat(6 * 1024 * 1024);
        assert!(c.call(json!({"operation":"storage","method":"module_save","name":"large",
            "path":path,"output":{"kind":"Literal","value":output},"callables":{},"requires":[],"conservative":[]})).ok);
        let request =
            json!({"operation":"storage","method":"module_get","name":"large","path":path});
        assert!(c.call(request.clone()).ok);
        // A batch can exceed the frame bound even though each reply fits.
        let calls = vec![request; 3];
        c.input
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let replies = c.batch(calls);
        assert!(replies
            .iter()
            .all(|r| !r.ok && r.error.as_ref().unwrap().code == "resource-limit"));
        c.command("abort");
        drop((c, host));
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn external_sigkill_rolls_back_an_uncommitted_module_result() {
        let (root, host) = fixture();
        let script = root.join("killed.lua");
        let path = probe_path(&root);
        std::fs::write(&script, r#"
local N,J=require('typeql.native'),require('typeql.json')
local read={operation='storage',method='module_get',name='probe',path=arg[1]}
assert(N.request(read).output.value=='previous')
N.request{operation='storage',method='module_save',name='probe',path=arg[1],
  output={kind='Literal',value='uncommitted'},callables=J.object(),requires=J.array(),conservative=J.array()}
assert(N.request(read).output.value=='uncommitted')
local marker=assert(io.open('probe-written','w'));marker:close();while true do end
"#).unwrap();
        // Script binding records its input inventory before opening the command.
        // Take the rollback baseline after that startup, as for the killed run.
        let startup = host.connect().unwrap();
        host.bind_script(startup.session).unwrap();
        drop(startup);
        let mut before = Client::new(&host);
        before.command("begin");
        assert!(before.call(read_probe(&path)).ok);
        assert!(before.call(save_probe(&path, "previous")).ok);
        before.command("commit");
        drop(before);
        let endpoint = host.connect().unwrap();
        let engine = host.bind_script(endpoint.session).unwrap();
        let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_owned();
        let workspace = Workspace {
            root: root.clone(),
            library,
            entrypoint: "project".into(),
        };
        let mut command = std::process::Command::new(crate::platform::worker_binary().unwrap());
        workspace.configure(&mut command);
        command
            .args(["worker", "--run"])
            .arg(script)
            .arg(&path)
            .env("TYPEQL_ENGINE_SESSION", endpoint.session.to_string())
            .env("TYPEQL_ENGINE_ID", engine.to_string())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped());
        crate::worker::inherit(&mut command, &endpoint).unwrap();
        let mut child = command.spawn().unwrap();
        drop(command);
        drop(endpoint);
        // Startup validates SDK inputs and can contend with parallel builds.
        // Measure crash recovery separately from that readiness wait.
        let startup_deadline = Instant::now() + Duration::from_secs(30);
        while !root.join("probe-written").exists() {
            if child.try_wait().unwrap().is_some() || Instant::now() >= startup_deadline {
                let _ = child.kill();
                let output = child.wait_with_output().unwrap();
                panic!(
                    "module save worker did not become ready: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let before = host.stats().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        child.kill().unwrap();
        child.wait().unwrap();
        while host.stats().unwrap()["aborts"].as_u64().unwrap()
            == before["aborts"].as_u64().unwrap()
        {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let mut c = Client::new(&host);
        c.command("begin");
        let probe = c.call(read_probe(&path));
        assert!(probe.ok, "{:?}", probe.error);
        assert_eq!(probe.value["output"]["value"], "previous");
        c.command("abort");
        drop((c, host));
        std::fs::remove_dir_all(root).unwrap();
    }
}
