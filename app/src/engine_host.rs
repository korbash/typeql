//! Semantic state belongs to this thread, never to a disposable Lua process.
use crate::{protocol, workspace::Workspace};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::PathBuf,
    sync::{mpsc, Arc, Mutex},
    thread::JoinHandle,
    time::Instant,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::mpsc as channel,
};
use typeql_core::{CoreError, Engine, EngineInputs};
use typeql_protocol::engine::{Call, Codec, Reply, VERSION};

type Answer<T> = mpsc::Sender<Result<T, String>>;
fn normalized_workspace(mut workspace: Workspace) -> Workspace {
    workspace.root = PathBuf::from(crate::platform::normalized(&workspace.root));
    workspace.library = PathBuf::from(crate::platform::normalized(&workspace.library));
    workspace
}
enum Message {
    Connect(Answer<Endpoint>),
    Bind(u64, Value, bool, bool, Answer<u64>),
    Batch(u64, Vec<Call>, tokio::sync::oneshot::Sender<Vec<Reply>>),
    Disconnect(u64),
    Invalidate,
    Refresh(Workspace, Answer<()>),
    Stats(Answer<Value>),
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
    sender: channel::UnboundedSender<Message>,
    _lifetime: Arc<Lifetime>,
    pub observed: Arc<Mutex<BTreeMap<PathBuf, Option<crate::inputs::Stamp>>>>,
    pub rebuild: Arc<std::sync::atomic::AtomicU64>,
}
struct Lifetime {
    sender: channel::UnboundedSender<Message>,
    thread: Mutex<Option<JoinHandle<()>>>,
}
impl Drop for Lifetime {
    fn drop(&mut self) {
        let _ = self.sender.send(Message::Stop);
        if let Some(thread) = self.thread.get_mut().unwrap().take() {
            let _ = thread.join();
        }
    }
}
impl Host {
    pub fn start(workspace: Workspace) -> Result<Self, String> {
        let workspace = normalized_workspace(workspace);
        let (sender, mut receiver) = channel::unbounded_channel();
        let (ready, result) = mpsc::channel();
        let observed = Arc::new(Mutex::new(BTreeMap::new()));
        let observed_thread = observed.clone();
        let rebuild = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let rebuild_thread = rebuild.clone();
        let send = sender.clone();
        let thread = std::thread::Builder::new()
            .name("typeql-engine".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                let tasks = tokio::task::LocalSet::new();
                tasks.block_on(&runtime, async move {
                    let mut state = match State::new(workspace, observed_thread, rebuild_thread) {
                        Ok(state) => {
                            let _ = ready.send(Ok(()));
                            state
                        }
                        Err(error) => {
                            let _ = ready.send(Err(error.to_string()));
                            return;
                        }
                    };
                    while let Some(message) = receiver.recv().await {
                        match message {
                            Message::Connect(answer) => {
                                let result = state.connect(send.clone());
                                let _ = answer.send(result);
                            }
                            Message::Bind(session, overlays, builder, isolated, answer) => state
                                .bindings
                                .push_back((session, overlays, builder, isolated, answer)),
                            Message::Batch(session, calls, answer) => {
                                state.pending.push_back(Batch {
                                    session,
                                    calls: calls.into(),
                                    replies: Vec::new(),
                                    answer,
                                })
                            }
                            Message::Disconnect(session) => state.disconnect(session),
                            Message::Invalidate => state.retire_overlays(),
                            Message::Refresh(workspace, answer) => {
                                state.refreshes.push_back((workspace, answer))
                            }
                            Message::Stats(answer) => {
                                let _ = answer.send(Ok(state.stats()));
                            }
                            Message::Stop => break,
                        }
                        state.drive();
                    }
                    state.shutdown();
                });
            })
            .map_err(|e| e.to_string())?;
        result.recv().map_err(|e| e.to_string())??;
        Ok(Self {
            sender: sender.clone(),
            _lifetime: Arc::new(Lifetime {
                sender,
                thread: Mutex::new(Some(thread)),
            }),
            observed,
            rebuild,
        })
    }
    pub fn connect(&self) -> Result<Endpoint, String> {
        let (send, receive) = mpsc::channel();
        self.sender
            .send(Message::Connect(send))
            .map_err(|e| e.to_string())?;
        receive.recv().map_err(|e| e.to_string())?
    }
    pub fn bind(
        &self,
        session: u64,
        overlays: Value,
        builder: bool,
        isolated: bool,
    ) -> mpsc::Receiver<Result<u64, String>> {
        let (send, receive) = mpsc::channel();
        let _ = self
            .sender
            .send(Message::Bind(session, overlays, builder, isolated, send));
        receive
    }
    pub fn disconnect(&self, session: u64) {
        let _ = self.sender.send(Message::Disconnect(session));
    }
    pub fn invalidate_overlays(&self) {
        let _ = self.sender.send(Message::Invalidate);
    }
    pub fn refresh(&self, workspace: Workspace) -> mpsc::Receiver<Result<(), String>> {
        let (send, receive) = mpsc::channel();
        let _ = self.sender.send(Message::Refresh(workspace, send));
        receive
    }
    pub fn stats(&self) -> Result<Value, String> {
        let (send, receive) = mpsc::channel();
        self.sender
            .send(Message::Stats(send))
            .map_err(|e| e.to_string())?;
        receive.recv().map_err(|e| e.to_string())?
    }
}

struct OwnedEngine {
    engine: Engine,
    owner: Option<u64>,
    path: Option<PathBuf>,
    retired: bool,
    context_session: Option<u64>,
}
struct Session {
    engine: Option<u64>,
    builder: bool,
    handshake: bool,
}
struct Batch {
    session: u64,
    calls: VecDeque<Call>,
    replies: Vec<Reply>,
    answer: tokio::sync::oneshot::Sender<Vec<Reply>>,
}
struct State {
    workspace: Workspace,
    engines: HashMap<u64, OwnedEngine>,
    sessions: HashMap<u64, Session>,
    pending: VecDeque<Batch>,
    bindings: VecDeque<(u64, Value, bool, bool, Answer<u64>)>,
    overlay: Option<(Value, u64)>,
    sequence: u64,
    calls: u64,
    aborts: u64,
    commits: u64,
    methods: BTreeMap<String, (u64, u64)>,
    observed: Arc<Mutex<BTreeMap<PathBuf, Option<crate::inputs::Stamp>>>>,
    rebuild: Arc<std::sync::atomic::AtomicU64>,
    engine_hash: String,
    snapshot: crate::inputs::Snapshot,
    refreshes: VecDeque<(Workspace, Answer<()>)>,
}
impl State {
    fn inputs(&self, overlays: &Value) -> EngineInputs {
        let mut inputs = EngineInputs {
            root: self.workspace.root.clone(),
            library: Some(self.workspace.library.clone()),
            artifacts: Vec::new(),
            engine_hash: self.engine_hash.clone(),
            ..Default::default()
        };
        for overlay in overlays.as_array().into_iter().flatten() {
            if let Some(path) = overlay["uri"]
                .as_str()
                .and_then(|uri| crate::platform::uri_path(uri).ok())
            {
                inputs.overlays.insert(
                    crate::platform::normalized(&path),
                    overlay["source"].as_str().map(str::to_owned),
                );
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
    fn new(
        workspace: Workspace,
        observed: Arc<Mutex<BTreeMap<PathBuf, Option<crate::inputs::Stamp>>>>,
        rebuild: Arc<std::sync::atomic::AtomicU64>,
    ) -> Result<Self, CoreError> {
        let snapshot = crate::inputs::Snapshot::scan(
            &workspace.root,
            Some(&workspace.library),
            &[],
            None,
            &[],
        )?;
        let engine_hash =
            std::env::var("TYPEQL_ENGINE_HASH").unwrap_or_else(|_| typeql_core::ENGINE_HASH.into());
        let saved = Engine::open(workspace.store_path())?;
        let mut state = Self {
            workspace,
            engines: HashMap::new(),
            sessions: HashMap::new(),
            pending: VecDeque::new(),
            bindings: VecDeque::new(),
            overlay: None,
            sequence: 1,
            calls: 0,
            aborts: 0,
            commits: 0,
            methods: BTreeMap::new(),
            observed,
            rebuild,
            engine_hash,
            snapshot,
            refreshes: VecDeque::new(),
        };
        let mut saved = saved;
        saved.configure_snapshot(state.inputs(&json!([])), state.snapshot.clone())?;
        state.engines.insert(
            1,
            OwnedEngine {
                engine: saved,
                owner: None,
                path: None,
                retired: false,
                context_session: None,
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
                handshake: false,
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
            let server = tokio::net::windows::named_pipe::ServerOptions::new()
                .first_pipe_instance(true)
                .create(&pipe)
                .map_err(|e| e.to_string())?;
            tokio::task::spawn_local(async move {
                if server.connect().await.is_ok() {
                    connection(server, session, sender).await;
                } else {
                    let _ = sender.send(Message::Disconnect(session));
                }
            });
            Ok(Endpoint { session, pipe })
        }
    }
    fn disconnect(&mut self, session: u64) {
        self.sessions.remove(&session);
        for engine in self.engines.values_mut() {
            if engine.owner == Some(session) {
                let _ = engine.engine.command("abort");
                engine.owner = None;
                self.aborts += 1;
            }
        }
        self.pending.retain(|batch| batch.session != session);
        self.bindings.retain(|binding| binding.0 != session);
        self.collect();
    }
    fn retire_overlays(&mut self) {
        self.overlay = None;
        for (id, engine) in &mut self.engines {
            if *id != 1 {
                engine.retired = true;
            }
        }
        self.collect();
    }
    fn collect(&mut self) {
        let retired: Vec<_> = self
            .engines
            .iter()
            .filter(|(id, e)| {
                e.retired
                    && e.owner.is_none()
                    && !self.sessions.values().any(|s| s.engine == Some(**id))
            })
            .map(|(id, _)| *id)
            .collect();
        for id in retired {
            if let Some(engine) = self.engines.remove(&id) {
                let path = engine.path.clone();
                drop(engine);
                if let Some(path) = path {
                    remove_store(&path);
                }
            }
        }
    }
    fn bind_engine(
        &mut self,
        session: u64,
        overlays: Value,
        builder: bool,
        isolated: bool,
    ) -> Result<u64, String> {
        if !self.sessions.contains_key(&session) {
            return Err("engine session disconnected".into());
        }
        let inputs = self.inputs(&overlays);
        let unsaved = !inputs.overlays.is_empty()
            && inputs
                .overlays
                .iter()
                .any(|(path, source)| std::fs::read_to_string(path).ok() != *source);
        let id = if isolated {
            self.new_overlay(overlays, inputs)?
        } else if !unsaved {
            self.retire_overlays();
            1
        } else if let Some((current, id)) = &self.overlay {
            if current == &overlays {
                *id
            } else {
                self.new_overlay(overlays, inputs)?
            }
        } else {
            self.new_overlay(overlays, inputs)?
        };
        let entry = self.sessions.get_mut(&session).unwrap();
        entry.engine = Some(id);
        entry.builder = builder;
        Ok(id)
    }
    fn new_overlay(&mut self, overlays: Value, inputs: EngineInputs) -> Result<u64, String> {
        self.retire_overlays();
        let directory = self.workspace.root.join(".typeql/overlays");
        std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
        let path = directory.join(format!("{}.redb", uuid::Uuid::new_v4()));
        self.engines[&1]
            .engine
            .checkpoint(&path)
            .map_err(|e| e.to_string())?;
        let result = (|| {
            let mut engine = Engine::open(&path)?;
            engine.configure_snapshot(inputs, self.snapshot.clone())?;
            // Views and expression locators belong to this buffer generation,
            // even when its saved model graph is identical to the seed.
            engine.command("begin")?;
            engine.request(json!({"operation":"explorer","method":"invalidate"}))?;
            engine.command("commit")?;
            Ok::<_, CoreError>(engine)
        })();
        let engine = match result {
            Ok(engine) => engine,
            Err(error) => {
                remove_store(&path);
                return Err(error.to_string());
            }
        };
        self.sequence += 1;
        let id = self.sequence;
        self.engines.insert(
            id,
            OwnedEngine {
                engine,
                owner: None,
                path: Some(path),
                retired: false,
                context_session: None,
            },
        );
        self.overlay = Some((overlays, id));
        Ok(id)
    }
    fn refresh(&mut self, workspace: Workspace) -> Result<(), String> {
        let workspace = normalized_workspace(workspace);
        if workspace.root != self.workspace.root {
            return Err("Project root changed; restart TypeQL".into());
        }
        workspace.verify()?;
        let artifacts = [];
        let snapshot = crate::inputs::Snapshot::scan(
            &workspace.root,
            Some(&workspace.library),
            &artifacts,
            Some(&self.snapshot),
            &artifacts,
        )?;
        self.engine_hash =
            std::env::var("TYPEQL_ENGINE_HASH").unwrap_or_else(|_| typeql_core::ENGINE_HASH.into());
        self.workspace = workspace;
        self.snapshot = snapshot;
        self.retire_overlays();
        let inputs = self.inputs(&json!([]));
        let snapshot = self.snapshot.clone();
        self.engines
            .get_mut(&1)
            .unwrap()
            .engine
            .configure_snapshot(inputs, snapshot)
            .map_err(|e| e.to_string())
    }
    fn drive(&mut self) {
        // Waiting frames stay in the actor. The socket reader can still report EOF.
        let mut progress = true;
        while progress {
            progress = false;
            if self.engines[&1].owner.is_none() {
                while let Some((workspace, answer)) = self.refreshes.pop_front() {
                    let result = self.refresh(workspace);
                    let _ = answer.send(result);
                    progress = true;
                }
                while let Some((session, overlays, builder, isolated, answer)) =
                    self.bindings.pop_front()
                {
                    let result = self.bind_engine(session, overlays, builder, isolated);
                    let _ = answer.send(result);
                    progress = true;
                }
            }
            for _ in 0..self.pending.len() {
                let mut batch = self.pending.pop_front().unwrap();
                if batch.answer.is_closed() {
                    self.disconnect(batch.session);
                    continue;
                }
                while let Some(call) = batch.calls.front() {
                    let owner = self.engines.get(&call.engine).and_then(|e| e.owner);
                    if owner.is_some_and(|owner| owner != batch.session) {
                        break;
                    }
                    let call = batch.calls.pop_front().unwrap();
                    batch.replies.push(self.dispatch(batch.session, call));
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
        let mut result = self.execute(session, packet);
        if self.sessions.get(&session).is_some_and(|s| !s.builder)
            && matches!(
                result,
                Err(CoreError::Restart(_) | CoreError::Rebind | CoreError::InputConflict(_))
            )
        {
            let reason = if matches!(result, Err(CoreError::Rebind)) {
                "rebind"
            } else {
                "restart"
            };
            if let Some(engine) = self.engines.get_mut(&engine) {
                if engine.owner == Some(session) {
                    let _ = engine.engine.command("abort");
                    engine.owner = None;
                    self.aborts += 1;
                }
            }
            self.rebuild
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            result = Err(CoreError::ModelPending {
                binding: reason == "rebind",
            });
        }
        let ns = start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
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
        if call["operation"] == "transport" && call["method"] == "scope_index" {
            let source =
                std::fs::read_to_string(call["path"].as_str().ok_or("missing source path")?)
                    .map_err(|e| CoreError::Invalid(e.to_string()))?;
            return if call["bindings"] == true {
                Ok(
                    json!({"scopes":crate::syntax::lexical_scopes(&source)?,"offsets":crate::syntax::probe_offsets(&source)?,"functions":crate::syntax::callable_bindings(&source)?}),
                )
            } else {
                serde_json::to_value(crate::syntax::lexical_scopes(&source)?)
                    .map_err(|e| e.to_string().into())
            };
        }
        let builder = entry.builder;
        if builder && call["operation"] == "storage" && call["method"] == "file" {
            if let Some(path) = call["path"].as_str() {
                let path = PathBuf::from(path);
                self.observed
                    .lock()
                    .unwrap()
                    .entry(path.clone())
                    .or_insert_with(|| crate::inputs::Stamp::at(&path));
            }
        }
        let engine = self
            .engines
            .get_mut(&packet.engine)
            .ok_or("unknown engine")?;
        if engine.owner.is_none() && engine.context_session != Some(session) {
            engine.engine.reset_session();
            engine.context_session = Some(session);
        }
        let method = call["method"].as_str().unwrap_or("");
        if call["operation"] == "storage" && matches!(method, "begin" | "commit" | "abort") {
            // Imports can observe source files before the explicit Lua command.
            if method == "begin" && engine.owner == Some(session) {
                return Ok(json!(true));
            }
            if method != "begin" && engine.owner != Some(session) {
                return Err("command belongs to another session".into());
            }
            let result = engine.engine.command(method);
            if method == "begin" && result.is_ok() {
                engine.owner = Some(session);
            } else if method != "begin" {
                if result.is_err() {
                    let _ = engine.engine.command("abort");
                }
                engine.owner = None;
                if method == "commit" && result.is_ok() {
                    self.commits += 1;
                } else {
                    self.aborts += 1;
                }
            }
            return result.map(|()| json!(true));
        }
        // Command counters can be read after commit without opening a new
        // implicit command and resetting the just-completed request's stats.
        if engine.owner.is_none() && call["operation"] == "storage" && call["method"] == "stats" {
            return engine.engine.request(call);
        }
        if engine.owner.is_none() {
            engine.engine.command("begin")?;
            engine.owner = Some(session);
        }
        let missing_saved_registry = packet.engine == 1
            && !builder
            && call["operation"] == "storage"
            && call["method"] == "registry_get";
        let rebind = call["operation"] == "control" && call["method"] == "rebind";
        let result = engine.engine.request(call);
        if !builder
            && (result
                .as_ref()
                .is_err_and(|e| matches!(e, CoreError::Restart(_) | CoreError::Rebind))
                || missing_saved_registry && result.as_ref().is_ok_and(Value::is_null)
                || rebind)
        {
            let reason = if rebind || matches!(result, Err(CoreError::Rebind)) {
                "rebind"
            } else {
                "restart"
            };
            let _ = engine.engine.command("abort");
            engine.owner = None;
            self.aborts += 1;
            self.rebuild
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            return Err(CoreError::ModelPending {
                binding: reason == "rebind",
            });
        }
        result
    }
    fn stats(&self) -> Value {
        json!({"calls":self.calls,"commits":self.commits,"aborts":self.aborts,"sessions":self.sessions.len(),"engines":self.engines.len(),"database_opens":self.engines.values().map(|e|e.engine.database_opens()).sum::<u64>(),"saved_database_opens":self.engines[&1].engine.database_opens(),"methods":self.methods})
    }
    fn shutdown(&mut self) {
        let sessions: Vec<_> = self.sessions.keys().copied().collect();
        for session in sessions {
            self.disconnect(session);
        }
        self.retire_overlays();
        self.engines.clear();
    }
}
fn remove_store(path: &std::path::Path) {
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(format!("{}.lock", path.display()));
    let _ = std::fs::remove_dir_all(format!("{}.waiters", path.display()));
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
    let (responses, mut receive) =
        channel::unbounded_channel::<(Codec, tokio::sync::oneshot::Receiver<Vec<Reply>>)>();
    let writer = tokio::task::spawn_local(async move {
        while let Some((codec, response)) = receive.recv().await {
            let Ok(response) = response.await else {
                break;
            };
            let mut bytes = Vec::new();
            if codec.write(&mut bytes, &response).is_err()
                || output.write_all(&bytes).await.is_err()
            {
                break;
            }
        }
    });
    while let Ok(Some((codec, calls))) = frame(&mut input).await {
        let (answer, result) = tokio::sync::oneshot::channel();
        if sender.send(Message::Batch(session, calls, answer)).is_err()
            || responses.send((codec, result)).is_err()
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
                .bind(client.session, json!([]), true, false)
                .recv()
                .unwrap()
                .unwrap();
            client
        }
        fn call(&mut self, call: Value) -> Reply {
            self.batch(vec![call]).remove(0)
        }
        fn batch(&mut self, calls: Vec<Value>) -> Vec<Reply> {
            let calls: Vec<_> = calls
                .into_iter()
                .map(|call| Call {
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
    fn explicit_rebind_is_consumed_by_the_host_and_releases_the_command() {
        let (root, host) = fixture();
        let mut client = Client::new(&host);
        host.bind(client.session, json!([]), false, false)
            .recv()
            .unwrap()
            .unwrap();
        client.command("begin");
        let reply = client.call(json!({"operation":"control","method":"rebind"}));
        assert!(!reply.ok);
        assert_eq!(reply.error.unwrap().code, "binding-pending");
        assert_eq!(host.rebuild.load(std::sync::atomic::Ordering::Acquire), 1);
        client.command("begin");
        assert!(client.call(json!({"operation":"allocate"})).ok);
        client.command("commit");
        drop(client);
        drop(host);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn identity_maps_have_the_same_canonical_order_in_both_transports() {
        let (root, host) = fixture();
        let mut client = Client::new(&host);
        let first:Value=serde_json::from_str(r#"{"operation":"storage","method":"identity","kind":"fixture","parts":{"a":1,"z":{"b":2,"y":3}},"distinct":false}"#).unwrap();
        let second:Value=serde_json::from_str(r#"{"operation":"storage","method":"identity","kind":"fixture","parts":{"z":{"y":3,"b":2},"a":1},"distinct":false}"#).unwrap();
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
    fn deferred_failure_is_reported_before_commit_and_rolls_back_the_callback() {
        let (root, host) = fixture();
        drop(host);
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
N.request{operation='allocate'}
N.request{operation='storage',method='lexical_put',path='fixture.lua',offset=0,ordinal=0,bindings={}}
local f=assert(io.open('callback-completed','w'));f:write('yes');f:close()
"#).unwrap();
        let baseline = Host::start(workspace.clone()).unwrap();
        let mut probe = Client::new(&baseline);
        probe.command("begin");
        let expected = probe.call(json!({"operation":"allocate"})).value;
        probe.command("abort");
        drop(probe);
        drop(baseline);
        let mut command = std::process::Command::new(crate::platform::worker_binary().unwrap());
        workspace.configure(&mut command);
        command
            .arg("worker")
            .arg("--run")
            .arg(&script)
            .env("TYPEQL_ENGINE_BATCH", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let status = crate::worker::run_remote(&workspace, &mut command).unwrap();
        assert!(!status.success());
        assert!(root.join("callback-completed").is_file());
        let host = Host::start(workspace).unwrap();
        let mut client = Client::new(&host);
        client.command("begin");
        assert_eq!(client.call(json!({"operation":"allocate"})).value, expected);
        client.command("commit");
        drop(client);
        drop(host);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn shutdown_aborts_commands_and_removes_host_owned_overlays() {
        let (root, host) = fixture();
        let mut client = Client::new(&host);
        client.command("begin");
        client.call(json!({"operation":"allocate"}));
        client.command("commit");
        let source = root.join("draft.lua");
        let overlay = json!([{"uri":crate::platform::file_uri(&source),"source":"return 1"}]);
        let other = host.connect().unwrap();
        let _ = host
            .bind(other.session, overlay, false, false)
            .recv()
            .unwrap()
            .unwrap();
        assert_eq!(
            std::fs::read_dir(root.join(".typeql/overlays"))
                .unwrap()
                .filter_map(Result::ok)
                .filter(|p| p.path().extension().is_some_and(|e| e == "redb"))
                .count(),
            1
        );
        client.command("begin");
        client.call(json!({"operation":"allocate"}));
        drop(host);
        assert_eq!(
            std::fs::read_dir(root.join(".typeql/overlays"))
                .unwrap()
                .count(),
            0
        );
        drop(client);
        drop(other);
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
        let mut client = Client::new(&host);
        client.command("begin");
        assert!(client.call(json!({"operation":"allocate"})).ok);
        client.command("commit");
        drop(client);
        drop(host);
        std::fs::remove_dir_all(root).unwrap();
    }
}
