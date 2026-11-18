//! Semantic state belongs to this thread, never to a disposable Lua process.
use crate::{protocol, workspace::Workspace};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::PathBuf,
    sync::{mpsc, Arc, Mutex, RwLock},
    thread::JoinHandle,
    time::Instant,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::mpsc as channel,
};
use typeql_core::{CoreError, Engine, EngineInputs};
use typeql_protocol::engine::{Call, Codec, Reply, VERSION};

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct EngineBinding {
    pub engine: u64,
    pub reset: bool,
}

type Answer<T> = mpsc::Sender<Result<T, String>>;
type Published = Arc<RwLock<Option<typeql_core::PublishedModel>>>;
fn normalized_workspace(mut workspace: Workspace) -> Workspace {
    workspace.root = PathBuf::from(crate::platform::normalized(&workspace.root));
    workspace.library = PathBuf::from(crate::platform::normalized(&workspace.library));
    workspace
}
enum Message {
    Connect(Answer<Endpoint>),
    Bind(u64, Value, bool, Answer<EngineBinding>),
    Script(u64, Value, Answer<u64>),
    Batch(u64, Vec<Call>, tokio::sync::oneshot::Sender<Vec<Reply>>),
    Disconnect(u64),
    Quiesce(u64, Answer<()>),
    RebuildBegin(Answer<()>),
    RebuildFinish(bool, BTreeMap<String, Option<String>>, Answer<Value>),
    Refresh(Workspace, crate::inputs::Snapshot, Answer<()>),
    Stats(Answer<Value>),
    Observed(u64, Answer<Value>),
    EnvironmentNames(Answer<Value>),
    Stop,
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
        if cfg!(test) {
            return Self::start_owned(workspace);
        }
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
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                let tasks = tokio::task::LocalSet::new();
                tasks.block_on(&runtime, async move {
                    let mut state=match State::new(workspace,model_inputs) {
                        Ok(mut state)=>{state.published=read_models;*state.published.write().unwrap()=Some(state.engines[&1].engine.published().unwrap());state},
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
                            Some(Message::Bind(session, options, builder, answer)) => {
                                state
                                    .bindings
                                    .push_back((session, options, builder, answer))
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
                            Some(Message::RebuildFinish(success,pending,answer)) => {let result=state.rebuild_finish(success,pending);let _=answer.send(result.map_err(|e|e.to_string()));}
                            Some(Message::Refresh(workspace, snapshot, answer)) => {
                                state.refreshes.push_back((workspace, snapshot, answer))
                            }
                            Some(Message::Stats(answer)) => {
                                let mut stats=state.stats();stats["saved_script_reserved"]=json!(state.sessions.values().any(Session::saved_script));
                                let _ = answer.send(Ok(stats));
                            }
                            Some(Message::EnvironmentNames(answer)) => { let mut names=std::collections::BTreeSet::new();for engine in state.engines.values() { if let Ok(found)=engine.engine.environment_names() { names.extend(found); } } let _=answer.send(Ok(json!(names))); }
                            Some(Message::Observed(session,answer)) => { let value=state.sessions.get(&session).map(Session::observed).or_else(||state.recent_inputs.remove(&session)).unwrap_or(Value::Null);let _=answer.send(Ok(value)); }
                            Some(Message::Stop) => break,
                            None => {}
                        }
                        state.drive();
                    }
                    state.shutdown();
                });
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
    pub(crate) fn read_model(&self, request: Value) -> Result<Value, String> {
        if let Some(remote) = &self.remote {
            return remote.call("read_model", request);
        }
        self.published
            .read()
            .unwrap()
            .as_ref()
            .ok_or("Saved model is unavailable")?
            .query(&request)
            .map_err(|e| e.to_string())
    }
    pub(crate) fn rebuild_begin(&self) -> Result<(), String> {
        let (send, receive) = mpsc::channel();
        self.sender
            .send(Message::RebuildBegin(send))
            .map_err(|e| e.to_string())?;
        receive.recv().map_err(|e| e.to_string())?
    }
    pub(crate) fn rebuild_finish(
        &self,
        success: bool,
        pending: BTreeMap<String, Option<String>>,
    ) -> Result<Value, String> {
        let (send, receive) = mpsc::channel();
        self.sender
            .send(Message::RebuildFinish(success, pending, send))
            .map_err(|e| e.to_string())?;
        receive.recv().map_err(|e| e.to_string())?
    }
    pub fn connect(&self) -> Result<Endpoint, String> {
        self.connect_cancellable(|| false)
    }
    pub fn connect_cancellable(&self, cancel: impl Fn() -> bool) -> Result<Endpoint, String> {
        if let Some(remote) = &self.remote {
            if cancel() {
                return Err(crate::worker::REQUEST_CANCELLED.into());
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
                return Err(crate::worker::REQUEST_CANCELLED.into());
            }
            if Instant::now() >= deadline {
                return Err("engine connection timed out".into());
            }
            match receive.recv_timeout(std::time::Duration::from_millis(2)) {
                Ok(result) => return result,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
    }
    pub fn bind(
        &self,
        session: u64,
        builder: bool,
    ) -> mpsc::Receiver<Result<EngineBinding, String>> {
        self.bind_environment(session, builder, Value::Null)
    }
    pub(crate) fn environment_projection(&self, environment: &Value) -> Result<Value, String> {
        use sha2::{Digest, Sha256};
        if environment["hashes"].is_object() && !environment["provider"].is_object() {
            return Ok(environment.clone());
        }
        let names = self.environment_names()?;
        let mut hashes = serde_json::Map::new();
        for name in names
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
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
    pub(crate) fn environment_names(&self) -> Result<Value, String> {
        if let Some(remote) = &self.remote {
            return remote.call("environment_names", Value::Null);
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
            .send(Message::Script(session, environment, send))
            .map_err(|e| e.to_string())?;
        receive.recv().map_err(|e| e.to_string())?
    }
    pub(crate) fn bind_environment(
        &self,
        session: u64,
        builder: bool,
        environment: Value,
    ) -> mpsc::Receiver<Result<EngineBinding, String>> {
        let (send, receive) = mpsc::channel();
        if let Some(remote) = &self.remote {
            let environment = match self.environment_projection(&environment) {
                Ok(value) => value,
                Err(error) => {
                    let _ = send.send(Err(error));
                    return receive;
                }
            };
            let remote = remote.clone();
            std::thread::spawn(move || {
                let result = remote
                    .call("bind", json!({"session":session,"environment":environment}))
                    .and_then(|value| serde_json::from_value(value).map_err(|e| e.to_string()));
                let _ = send.send(result);
            });
        } else {
            let _ = self.sender.send(Message::Bind(
                session,
                json!({"environment":environment}),
                builder,
                send,
            ));
        }
        receive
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
    pub fn refresh(&self, workspace: Workspace) -> mpsc::Receiver<Result<(), String>> {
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
                    let _ = send.send(Err(error));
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
    pub fn observed_inputs(&self, session: u64) -> Result<Value, String> {
        if let Some(remote) = &self.remote {
            return remote.call("observed", json!({"session":session}));
        }
        let (send, receive) = mpsc::channel();
        self.sender
            .send(Message::Observed(session, send))
            .map_err(|e| e.to_string())?;
        receive.recv().map_err(|e| e.to_string())?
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
    files: BTreeMap<String, Option<String>>,
    file_modes: BTreeMap<String, String>,
    environment: BTreeMap<String, Option<String>>,
}
impl Session {
    fn saved_script(&self) -> bool { self.script && self.engine == Some(1) }
    fn observed(&self) -> Value {
        json!({"files":self.files,"file_modes":self.file_modes,"environment":self.environment})
    }
}
struct Batch {
    session: u64,
    calls: VecDeque<Call>,
    replies: Vec<Reply>,
    answer: tokio::sync::oneshot::Sender<Vec<Reply>>,
}
struct State {
    published: Published,
    model_inputs: Option<Value>,
    workspace: Workspace,
    engines: HashMap<u64, OwnedEngine>,
    sessions: HashMap<u64, Session>,
    recent_inputs: BTreeMap<u64, Value>,
    pending: VecDeque<Batch>,
    bindings: VecDeque<(u64, Value, bool, Answer<EngineBinding>)>,
    sequence: u64,
    calls: u64,
    aborts: u64,
    commits: u64,
    methods: BTreeMap<String, (u64, u64)>,
    source_digests: BTreeMap<(String, bool), (Option<String>, Option<String>)>,
    engine_hash: String,
    snapshot: crate::inputs::Snapshot,
    refreshes: VecDeque<(Workspace, crate::inputs::Snapshot, Answer<()>)>,
    scripts: VecDeque<(u64, Value, Answer<u64>)>,
    rebuilding: bool,
    rebuild_failed: bool,
    rebuild_modules: Vec<String>,
    name_scopes: Vec<(String, bool)>,
    rebuild_barriers: u64,
    rebuild_memo_hits: u64,
}
impl State {
    fn script(&mut self, session: u64, environment: Value) -> Result<u64, String> {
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
            // A durable script owns runtime aliases across all its commands.
            // Do not reset them after its first commit or reuse another VM's.
            engine.engine.reset_runtime();
            engine.executor_session = Some(session);
            engine.engine.command("begin").map_err(|e| e.to_string())?;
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
    fn client_environment(inputs: &mut EngineInputs, environment: &Value) {
        if let Some(hashes) = environment["hashes"].as_object() {
            inputs.environment_hashes = hashes
                .iter()
                .map(|(name, value)| (name.clone(), value.as_str().map(str::to_owned)))
                .collect();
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
        if let Some(environment) = environment.as_object() {
            let configured = std::mem::take(&mut inputs.environment);
            for (name, value) in environment {
                if let Some(value) = value.as_str() {
                    inputs.environment.insert(name.clone(), value.into());
                }
            }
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
            recent_inputs: BTreeMap::new(),
            pending: VecDeque::new(),
            bindings: VecDeque::new(),
            sequence: 1,
            calls: 0,
            aborts: 0,
            commits: 0,
            methods: BTreeMap::new(),
            source_digests: BTreeMap::new(),
            engine_hash,
            snapshot,
            refreshes: VecDeque::new(),
            scripts: VecDeque::new(),
            rebuilding: false,
            rebuild_failed: false,
            rebuild_modules: Vec::new(),
            name_scopes: Vec::new(),
            rebuild_barriers: 0,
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
                files: BTreeMap::new(),
                file_modes: BTreeMap::new(),
                environment: BTreeMap::new(),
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
            if !entry.files.is_empty() || !entry.environment.is_empty() {
                self.recent_inputs.insert(session, entry.observed());
            }
            while self.recent_inputs.len() > 64 {
                self.recent_inputs.pop_first();
            }
            entry
                .cancel
                .store(true, std::sync::atomic::Ordering::Release);
        }
        for engine in self.engines.values_mut() {
            if engine.owner == Some(session) {
                if self.rebuilding {
                    self.rebuild_failed = true;
                } else {
                    let _ = engine.engine.command("abort");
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
    fn bind_engine(
        &mut self,
        session: u64,
        _options: Value,
        builder: bool,
        answer: Answer<EngineBinding>,
    ) {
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
                saved.engine.reset_query_runtime();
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
        self.engines.get_mut(&1).unwrap().engine.command("begin")?;
        self.engines.get(&1).unwrap().engine.saved_rebuild(true);
        self.name_scopes.clear();
        self.rebuilding = true;
        self.rebuild_failed = false;
        self.rebuild_modules.clear();
        self.rebuild_barriers = 0;
        self.rebuild_memo_hits = 0;
        Ok(())
    }
    fn rebuild_finish(
        &mut self,
        success: bool,
        pending: BTreeMap<String, Option<String>>,
    ) -> Result<Value, CoreError> {
        let saved = self.engines.get_mut(&1).unwrap();
        let finish_error = if success && !self.rebuild_failed {
            saved
                .engine
                .saved_names_finish()
                .and_then(|_| saved.engine.complete_saved(&pending).map(|_| ()))
                .err()
        } else {
            None
        };
        self.rebuild_failed |= finish_error.is_some();
        saved.engine.saved_names_end();
        self.name_scopes.clear();
        let attempted = saved
            .engine
            .request(json!({"operation":"storage","method":"stats"}))?;
        let result = if success && !self.rebuild_failed {
            saved.engine.command("commit")
        } else {
            saved.engine.command("abort")
        };
        self.rebuilding = false;
        saved.owner = None;
        saved.engine.saved_rebuild(true);
        if result.is_err() {
            let _ = saved.engine.command("abort");
        }
        result?;
        let mut stats = if success && !self.rebuild_failed {
            saved
                .engine
                .request(json!({"operation":"storage","method":"stats"}))?
        } else {
            attempted
        };
        stats["modules"] = json!(self.rebuild_modules);
        if let Some(error) = finish_error {
            stats["error"] = json!(error.to_string());
        }
        stats["barriers"] = json!(self.rebuild_barriers);
        stats["memo_hits"] = json!(self.rebuild_memo_hits);
        stats["committed"] = json!(success && !self.rebuild_failed);
        if success && !self.rebuild_failed {
            *self.published.write().unwrap() = Some(saved.engine.published()?);
        }
        Ok(stats)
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
            self.engines
                .get_mut(&1)
                .unwrap()
                .engine
                .configure_rebuild(inputs, snapshot)?;
            self.engines[&1]
                .engine
                .saved_names_begin(&self.workspace.entrypoint)?;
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
                    let result = self.refresh(workspace.clone(), snapshot.clone());
                    let _ = answer.send(result.map_err(|e| e.to_string()));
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
                let (session, options, builder, answer) = self.bindings.pop_front().unwrap();
                if !self.saved_available() {
                    self.bindings.push_back((session, options, builder, answer));
                    continue;
                }
                self.bind_engine(session, options, builder, answer);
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
                    let reply = self.dispatch(batch.session, call.clone());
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
    fn dispatch(&mut self, session: u64, packet: Call) -> Reply {
        let start = Instant::now();
        self.calls += 1;
        let key = format!(
            "{}:{}",
            packet.call["operation"].as_str().unwrap_or(""),
            packet.call["method"].as_str().unwrap_or("")
        );
        let engine = packet.engine;
        let measured = self.rebuilding
            && packet.session == session
            && packet.engine == 1
            && self
                .sessions
                .get(&session)
                .is_some_and(|entry| entry.handshake && entry.builder && entry.engine == Some(1));
        let barrier = packet
            .call
            .get("_construction_barrier")
            == Some(&json!(true));
        if measured && barrier {
            self.rebuild_barriers += 1;
        }
        let trace = std::env::var_os("TYPEQL_STORAGE_TRACE").is_some();
        let result = self.execute(session, packet);
        if measured
            && key == "storage:exported_call_start"
            && result.as_ref().is_ok_and(|value| value["hit"] == true)
        {
            self.rebuild_memo_hits += 1;
        }
        let ns = start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        if trace && ns >= 100_000_000 {
            eprintln!("typeql-call: engine={engine} method={key} elapsed_ns={ns}");
        }
        let entry = self.methods.entry(key).or_default();
        entry.0 += 1;
        entry.1 += ns;
        let mut reply = match result {
            Ok(value) => Reply::value(value, ns),
            Err(error) => Reply::failure(error.code(), error.to_string(), ns),
        };
        reply.semantic_epoch = self
            .engines
            .get(&engine)
            .map(|engine| engine.engine.semantic_epoch())
            .unwrap_or(0);
        reply.project_store = self
            .engines
            .get(&engine)
            .map(|engine| engine.engine.project_store())
            .unwrap_or(0);
        reply
    }
    fn execute(&mut self, session: u64, packet: Call) -> Result<Value, CoreError> {
        if packet.session != session {
            return Err("engine session mismatch".into());
        }
        let entry = self
            .sessions
            .get_mut(&session)
            .ok_or("engine session disconnected")?;
        let call = packet.call;
        if call["operation"] == "transport" && call["method"] == "handshake" {
            if call["version"] != VERSION
                || call
                    .get("engine_hash")
                    .is_some_and(|hash| hash != typeql_core::ENGINE_HASH)
            {
                return Err("incompatible engine transport version".into());
            }
            entry.handshake = true;
            return Ok(
                json!({"version":VERSION,"encoding":if call["encoding"]=="msgpack" {"msgpack"}else{"json"}}),
            );
        }
        if !entry.handshake || entry.engine != Some(packet.engine) {
            return Err("unbound engine session".into());
        }
        if call["operation"] == "transport"
            && matches!(
                call["method"].as_str(),
                Some(
                    "module_executing"
                        | "module_finished"
                        | "factory_executing"
                        | "factory_finished"
                )
            )
        {
            if !entry.builder || !self.rebuilding {
                return Err("declaration execution outside saved rebuild".into());
            }
            let method = call["method"].as_str().unwrap();
            let engine = &self.engines[&1].engine;
            if method.ends_with("_executing") {
                let factory = method == "factory_executing";
                let name = if factory {
                    self.workspace.entrypoint.clone()
                } else {
                    call["name"]
                        .as_str()
                        .ok_or("missing module name")?
                        .to_owned()
                };
                if !factory {
                    self.rebuild_modules.push(name.clone());
                }
                engine.saved_name_scope(&name, factory, true).map_err(|e| e.to_string())?;
                self.name_scopes.push((name, factory));
            } else {
                let factory = method == "factory_finished";
                let owner = self
                    .name_scopes
                    .last()
                    .filter(|owner| {
                        self.name_scopes.len() > 1
                            && owner.1 == factory
                            && (factory || call["name"] == owner.0)
                    })
                    .cloned()
                    .ok_or("unbalanced declaration execution")?;
                self.name_scopes.pop();
                if call["success"] == false {
                    engine.saved_name_failure(&owner.0, owner.1).map_err(|e| e.to_string())?;
                } else {
                    engine.saved_name_scope_finish(&owner.0,owner.1).map_err(|e|e.to_string())?;
                }
                let previous = self
                    .name_scopes
                    .last()
                    .ok_or("missing saved declaration owner")?;
                engine.saved_name_scope(&previous.0, previous.1, false).map_err(|e| e.to_string())?;
            }
            return Ok(json!(true));
        }
        let boundary = call["operation"] == "storage";
        if boundary && matches!(call["method"].as_str(), Some("file" | "file_bytes" | "lua_code_file")) {
            if let Some(path) = call["path"].as_str() {
                use sha2::{Digest, Sha256};
                let bytes = call["method"] == "file_bytes";
                if bytes
                    || entry
                        .file_modes
                        .get(path)
                        .is_none_or(|mode| mode != "bytes")
                {
                    let source = if bytes {
                        None
                    } else {
                        call["loaded_source"].as_str()
                    };
                    let content = source
                        .map(|s| s.as_bytes().to_vec())
                        .or_else(|| std::fs::read(path).ok());
                    let mode = if bytes { "bytes" } else { "source" };
                    // Reuse tokenization only for identical observed bytes.
                    // File reads and the core's commit guard still validate
                    // inputs; this retains digests rather than source buffers.
                    let raw = content
                        .as_ref()
                        .map(|content| format!("{:x}", Sha256::digest(content)));
                    let digest_key = (path.to_owned(), bytes);
                    let hash = if let Some((_, hash)) = self
                        .source_digests
                        .get(&digest_key)
                        .filter(|(previous, _)| previous == &raw)
                    {
                        hash.clone()
                    } else {
                        content.map(|content| {
                            if !bytes && path.ends_with(".lua") {
                                typeql_protocol::lua::fingerprint(&String::from_utf8_lossy(
                                    &content,
                                ))
                            } else {
                                raw.clone().unwrap()
                            }
                        })
                    };
                    self.source_digests.insert(digest_key, (raw, hash.clone()));
                    entry.files.insert(path.into(), hash);
                    entry.file_modes.insert(path.into(), mode.into());
                }
            }
        }
        if boundary && call["method"] == "environment" {
            if let Some(name) = call["name"].as_str() {
                entry.environment.insert(
                    name.into(),
                    if call.get("hash").is_some() {
                        call["hash"].as_str().map(str::to_owned)
                    } else {
                        self.engines
                            .get(&packet.engine)
                            .and_then(|engine| engine.engine.input_environment_hash(name))
                    },
                );
            }
        }
        if entry.aborted
            && !(boundary && matches!(call["method"].as_str(), Some("begin" | "abort")))
        {
            return Err(CoreError::Invalid(
                "session was aborted; explicit begin required".into(),
            ));
        }
        if boundary && call["method"] == "begin" {
            entry.aborted = false;
        }
        let engine = self
            .engines
            .get_mut(&packet.engine)
            .ok_or("unknown engine")?;
        if engine.owner.is_none() && engine.executor_session != Some(session) {
            engine.engine.reset_query_runtime();
            engine.executor_session = Some(session);
        }
        let method = call["method"].as_str().unwrap_or("");
        if call["operation"] == "storage" && matches!(method, "begin" | "commit" | "abort") {
            let script = call["script_path"].as_str();
            if script.is_some() && (method != "begin" || !entry.script) {
                return Err("script execution context requires a script session".into());
            }
            if packet.engine == 1 && self.rebuilding {
                return match method {
                    "begin" => {
                        entry.aborted = false;
                        engine.owner = Some(session);
                        Ok(json!(true))
                    }
                    "commit" => {
                        engine
                            .engine
                            .request(json!({"operation":"storage","method":"flush"}))?;
                        engine.owner = None;
                        Ok(json!(true))
                    }
                    "abort" => {
                        engine.engine.abort_unit_names();
                        entry.aborted = true;
                        engine.owner = None;
                        Ok(json!(true))
                    }
                    _ => unreachable!(),
                };
            }
            // Imports can observe source files before the explicit Lua command.
            if method == "begin" && engine.owner == Some(session) {
                if let Some(path) = script { engine.engine.script_module_begin(path)?; }
                return Ok(json!(true));
            }
            if method != "begin" && method != "abort" && engine.owner != Some(session) {
                return Err("command belongs to another session".into());
            }
            if method == "abort" && engine.owner.is_none() {
                entry.aborted = true;
                return Ok(json!(true));
            }
            let result = engine.engine.command(method).and_then(|()| {
                if method == "begin" {
                    if let Some(path) = script { engine.engine.script_module_begin(path)?; }
                }
                Ok(())
            });
            if method == "begin" && result.is_ok() {
                engine.owner = Some(session);
            } else if method != "begin" {
                if result.is_err() {
                    let _ = engine.engine.command("abort");
                }
                engine.owner = None;
                entry.aborted = method == "abort" || result.is_err();
                engine.engine.saved_names_end();
                if method == "commit" && result.is_ok() {
                    self.commits += 1;
                } else {
                    self.aborts += 1;
                }
            }
            if method == "commit" && result.is_ok() {
                let engine = &self.engines[&packet.engine];
                *self.published.write().unwrap() = Some(engine.engine.published()?);
            }
            return result.map(|()| json!(true));
        }
        // Command counters can be read after commit without opening a new
        // implicit command and resetting the just-completed request's stats.
        if engine.owner.is_none() && call["operation"] == "storage" && call["method"] == "stats" {
            return engine.engine.request(call);
        }
        if engine.owner.is_none() {
            if !self.rebuilding {
                engine.engine.command("begin")?;
            }
            engine.owner = Some(session);
        }
        if boundary && method == "type_node" {
            let request = serde_json::from_value(call).map_err(|error| CoreError::Invalid(error.to_string()))?;
            return engine.engine.type_node(request).map(Value::String);
        }
        if boundary && method == "module_get" {
            let name = call["name"].as_str().ok_or("missing module name")?;
            let path = call["path"].as_str().ok_or("missing module path")?;
            return engine.engine.module_get(name, path).map(|info| json!(info));
        }
        if boundary && method == "module_save" {
            let result = serde_json::from_value(call).map_err(|error| CoreError::Invalid(error.to_string()))?;
            return engine.engine.save_module_return(result).map(|output| json!(output));
        }
        if boundary && method == "module_callable" {
            let key = serde_json::from_value(call["key"].clone()).map_err(|error| CoreError::Invalid(error.to_string()))?;
            return engine.engine.module_callable(&key).map(|code| json!(code));
        }
        if boundary && method == "module_work" {
            let request = serde_json::from_value(call).map_err(|error| CoreError::Invalid(error.to_string()))?;
            return engine.engine.module_work(request).map(|work| json!(work));
        }
        if boundary && method == "exported_call_start" {
            let request = serde_json::from_value(call).map_err(|error| CoreError::Invalid(error.to_string()))?;
            return engine.engine.start_exported_call(request).map(|result| json!(result));
        }
        if boundary && method == "exported_call_cancel" {
            let key = call["key"].as_str().ok_or("missing exported call key")?;
            return engine.engine.cancel_exported_call(key).map(|()| json!(true));
        }
        if boundary && method == "exported_call_finish" {
            let request = serde_json::from_value(call).map_err(|error| CoreError::Invalid(error.to_string()))?;
            return engine.engine.finish_exported_call(request).map(|()| json!(true));
        }
        if call["operation"] == "compile" && method == "dimension" {
            let request = serde_json::from_value(call).map_err(|error| CoreError::Invalid(error.to_string()))?;
            return engine.engine.compile_dimension(request);
        }
        if call["operation"] == "module_graph" && method == "reference_view" {
            let input = serde_json::from_value(call["input"].clone()).map_err(|error| CoreError::Invalid(error.to_string()))?;
            return engine.engine.reference_view(input).map(|view| json!(view));
        }
        if call["operation"] == "module_graph" && method == "cell_identity" {
            let input = serde_json::from_value(call["value"].clone()).map_err(|error| CoreError::Invalid(error.to_string()))?;
            return engine.engine.cell_identity(input).map(|cell| json!(cell));
        }
        if call["operation"] == "module_graph" && method == "namespace_exports" {
            let request = serde_json::from_value(call).map_err(|error| CoreError::Invalid(error.to_string()))?;
            return engine.engine.namespace_exports(request).map(|exports| json!(exports));
        }
        if call["operation"] == "module_graph" && method == "namespace_names" {
            let namespace = call["namespace"].as_str().ok_or("missing namespace")?;
            let views = call.get("views").cloned().map(serde_json::from_value).transpose()
                .map_err(|error| CoreError::Invalid(error.to_string()))?.unwrap_or_default();
            return engine.engine.namespace_names(namespace, views).map(|names| json!(names));
        }
        if call["operation"] == "module_graph" && method == "namespace_object" {
            let namespace = call["namespace"].as_str().ok_or("missing namespace")?;
            let name = call["name"].as_str().ok_or("missing object name")?;
            return engine.engine.namespace_object(namespace, name).map(|shape| json!(shape));
        }
        if call["operation"] == "module_graph" && method == "append" {
            let batch = match serde_json::from_value(call) {
                Ok(batch) => batch,
                Err(error) => {
                    let error = CoreError::Invalid(error.to_string());
                    if packet.notification { engine.engine.notification_failed(error.clone()); }
                    return Err(error);
                }
            };
            engine.engine.name_facts(batch, packet.notification)?;
            return Ok(json!(true));
        }
        if packet.notification {
            engine.engine.notification(call)
        } else {
            engine.engine.request(call)
        }
    }
    fn stats(&self) -> Value {
        json!({"calls":self.calls,"commits":self.commits,"aborts":self.aborts,"sessions":self.sessions.len(),"engines":self.engines.len(),"database_opens":self.engines.values().map(|e|e.engine.database_opens()).sum::<u64>(),"saved_database_opens":self.engines[&1].engine.database_opens(),"methods":self.methods})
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
async fn frame(input: &mut (impl AsyncRead + Unpin)) -> Result<Option<(Codec, Vec<Call>)>, String> {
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
    let codec = Codec::detect(&body);
    codec.decode(&body).map(|calls| Some((codec, calls)))
}
async fn connection(
    stream: impl AsyncRead + AsyncWrite + Unpin + 'static,
    session: u64,
    sender: channel::UnboundedSender<Message>,
) {
    let (input, mut output) = tokio::io::split(stream);
    let mut input = tokio::io::BufReader::new(input);
    let (responses, mut receive) = channel::unbounded_channel::<(
        Codec,
        Vec<bool>,
        tokio::sync::oneshot::Receiver<Vec<Reply>>,
    )>();
    let (closed, mut closure) = tokio::sync::oneshot::channel();
    let writer = tokio::task::spawn_local(async move {
        while let Some((codec, notifications, response)) = receive.recv().await {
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
            if codec.write(&mut bytes, &response).is_err() {
                bytes.clear();
                let failures: Vec<_> = response
                    .iter()
                    .map(|_| {
                        Reply::failure("resource-limit", "engine response exceeds frame limit", 0)
                    })
                    .collect();
                if codec.write(&mut bytes, &failures).is_err() {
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
        let Ok(Some((codec, calls))) = framed else {
            break;
        };
        let (answer, result) = tokio::sync::oneshot::channel();
        let notifications = calls.iter().map(|call| call.notification).collect();
        if sender.send(Message::Batch(session, calls, answer)).is_err()
            || responses.send((codec, notifications, result)).is_err()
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
            let endpoint = host.connect().unwrap();
            let mut client = Self {
                session: endpoint.session,
                engine: 0,
                input: BufReader::new(endpoint.stream.try_clone().unwrap()),
                output: endpoint.stream,
            };
            let reply = client
                .call(json!({"operation":"transport","method":"handshake","version":VERSION}));
            assert!(reply.ok);
            client.engine = host
                .bind(client.session, true)
                .recv()
                .unwrap()
                .unwrap()
                .engine;
            client
        }
        fn call(&mut self, call: Value) -> Reply {
            self.batch(vec![call]).remove(0)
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
            protocol::write_message(&mut self.output, &serde_json::to_value(calls).unwrap())
                .unwrap();
            serde_json::from_value(protocol::read_message(&mut self.input).unwrap().unwrap())
                .unwrap()
        }
        fn command(&mut self, method: &str) {
            let reply = self.call(json!({"operation":"storage","method":method}));
            assert!(reply.ok, "{:?}", reply.error);
        }
    }
    fn fixture() -> (PathBuf, Host) {
        let root = std::env::temp_dir().join(format!("typeql-host-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_owned();
        let host = Host::start(Workspace {
            root: root.clone(),
            library,
            entrypoint: "project".into(),
        })
        .unwrap();
        (root, host)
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
    fn disconnected_writer_aborts_and_unblocks_another_session_without_reopening() {
        let (root, host) = fixture();
        let mut first = Client::new(&host);
        let mut second = Client::new(&host);
        first.command("begin");
        let allocated = first.call(json!({"operation":"allocate"}));
        assert!(allocated.ok);
        let before = host.stats().unwrap();
        let (send, receive) = mpsc::channel();
        let waiter = std::thread::spawn(move || {
            let result = second.call(json!({"operation":"allocate"}));
            second.command("commit");
            send.send(result).unwrap();
        });
        assert!(receive.recv_timeout(Duration::from_millis(20)).is_err());
        drop(first);
        let result = receive.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(result.ok);
        assert_eq!(result.value, allocated.value);
        waiter.join().unwrap();
        let after = host.stats().unwrap();
        assert_eq!(
            before["saved_database_opens"],
            after["saved_database_opens"]
        );
        assert_eq!(after["aborts"], 1);
        let mut third = Client::new(&host);
        let next = third.call(json!({"operation":"allocate"}));
        assert!(next.ok);
        assert_eq!(next.value.as_u64(), allocated.value.as_u64().map(|v| v + 1));
        third.command("commit");
        drop(third);
        drop(host);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn batches_preserve_order_and_session_ownership() {
        let (root, host) = fixture();
        let mut client = Client::new(&host);
        let replies = client.batch(vec![
            json!({"operation":"storage","method":"begin"}),
            json!({"operation":"allocate"}),
            json!({"operation":"allocate"}),
            json!({"operation":"storage","method":"commit"}),
        ]);
        assert!(replies.iter().all(|r| r.ok));
        assert_eq!(
            replies[2].value.as_u64(),
            replies[1].value.as_u64().map(|v| v + 1)
        );
        client.session += 100;
        let rejected = client.call(json!({"operation":"allocate"}));
        assert!(!rejected.ok);
        assert_eq!(rejected.error.unwrap().code, "invalid-request");
        drop(client);
        drop(host);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn typed_set_declarations_accept_both_object_key_orders() {
        let (root, host) = fixture();
        let mut client = Client::new(&host);
        let first:Value=serde_json::from_str(r#"{"operation":"storage","method":"type_node","kind":"nominal-dimension","parts":{"name":"String","builtin":"String"}}"#).unwrap();
        let second:Value=serde_json::from_str(r#"{"operation":"storage","method":"type_node","kind":"nominal-dimension","parts":{"builtin":"String","name":"String"}}"#).unwrap();
        client.command("begin");
        let left = client.call(first);
        let right = client.call(second);
        assert!(left.ok && right.ok);
        assert_eq!(left.value, right.value);
        client.command("commit");
        drop(client);
        drop(host);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn failed_write_is_reported_at_its_boundary_and_rolls_back_the_callback() {
        for synchronous in [true, false] {
            let (root, baseline) = fixture();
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
local id=N.request{operation='allocate'}
N.request{operation='storage',method='definition_put',id=id,definition={kind='Literal',value=7}}
assert(N.request{operation='storage',method='definition_get',id=id}.value==7)
local sequence=assert(io.open('fault-value-id','w'));sequence:write(id);sequence:close()
local invalid=SYNCHRONOUS and {operation='storage',method='definition_put',id=id,definition={kind='InvalidFaultFixture'}} or {operation='module_graph',method='invalid-fault-fixture'}
assert(pcall(SYNCHRONOUS and N.request or N.emit,invalid)==not SYNCHRONOUS,'only synchronous writes fail at the call')
assert(pcall(N.request,{operation='allocate'})==not SYNCHRONOUS)
local f=assert(io.open('callback-completed','w'));f:write('yes');f:close()
    "#.replace("SYNCHRONOUS", if synchronous { "true" } else { "false" })).unwrap();
            let mut probe = Client::new(&baseline);
            probe.command("begin");
            assert!(probe.call(json!({"operation":"allocate"})).ok);
            probe.command("abort");
            drop(probe);
            drop(baseline);
            let mut command = std::process::Command::new(crate::platform::worker_binary().unwrap());
            workspace.configure(&mut command);
            command
                .arg("worker")
                .arg("--run")
                .arg(&script)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::inherit());
            let status = crate::worker::run_remote(&workspace, &mut command).unwrap();
            assert!(!status.success());
            assert!(root.join("callback-completed").is_file());
            let host = Host::start(workspace).unwrap();
            let mut client = Client::new(&host);
            client.command("begin");
            assert!(client.call(json!({"operation":"allocate"})).ok);
            let id: u64 = std::fs::read_to_string(root.join("fault-value-id")).unwrap().parse().unwrap();
            assert!(!client.call(json!({"operation":"storage","method":"definition_get","id":id})).ok);
            client.command("commit");
            drop(client);
            drop(host);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn aborted_sessions_reject_implicit_work_until_explicit_begin() {
        let (root, host) = fixture();
        let mut c = Client::new(&host);
        c.command("begin");
        let id = c.call(json!({"operation":"allocate"})).value;
        c.command("abort");
        assert!(!c.call(json!({"operation":"allocate"})).ok);
        assert!(!c.call(json!({"operation":"storage","method":"commit"})).ok);
        c.command("begin");
        assert_eq!(c.call(json!({"operation":"allocate"})).value, id);
        c.command("commit");
        drop((c, host));
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn oversized_reply_returns_an_error_instead_of_holding_the_session() {
        let (root, host) = fixture();
        let mut c = Client::new(&host);
        c.command("begin");
        let id = c.call(json!({"operation":"allocate"})).value;
        for n in 0..3 {
            assert!(c.call(json!({"operation":"storage","method":"definition_put","id":id.as_u64().unwrap()+n,"definition":{"kind":"Literal","value":"x".repeat(6*1024*1024)}})).ok);
        }
        // A batch can exceed the frame bound even though each request and row fits.
        let calls=(0..3).map(|n|json!({"operation":"storage","method":"definition_get","id":id.as_u64().unwrap()+n})).collect();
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
    fn external_sigkill_rolls_back_without_reopening_the_saved_database() {
        let (root, host) = fixture();
        let script = root.join("killed.lua");
        std::fs::write(&script,"local n=require('typeql.native');local id=n.request{operation='allocate'};local f=assert(io.open('allocated','w'));f:write(id);f:close();while true do end").unwrap();
        // Script binding records its input inventory before opening the command.
        // Take the rollback baseline after that startup, as for the killed run.
        let startup = host.connect().unwrap();
        host.bind_script(startup.session).unwrap();
        drop(startup);
        let mut probe = Client::new(&host);
        probe.command("begin");
        let expected = probe.call(json!({"operation":"allocate"})).value;
        probe.command("abort");
        drop(probe);
        let endpoint = host.connect().unwrap();
        let engine = host
            .bind_script(endpoint.session)
            .unwrap();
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
        while !root.join("allocated").exists() {
            if child.try_wait().unwrap().is_some() || Instant::now() >= startup_deadline {
                let _ = child.kill();
                let output = child.wait_with_output().unwrap();
                panic!(
                    "allocation worker did not become ready: {}",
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
        assert_eq!(
            before["saved_database_opens"],
            host.stats().unwrap()["saved_database_opens"]
        );
        let mut c = Client::new(&host);
        c.command("begin");
        assert_eq!(c.call(json!({"operation":"allocate"})).value, expected);
        c.command("abort");
        drop((c, host));
        std::fs::remove_dir_all(root).unwrap();
    }
}
