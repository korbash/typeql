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

type InputListener = Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>;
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
    Refresh(Workspace, crate::inputs::Snapshot, Answer<()>),
    Copied(
        u64,
        Value,
        EngineInputs,
        PathBuf,
        std::fs::File,
        Answer<u64>,
        Result<(), String>,
    ),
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
    pub input_listener: InputListener,
    pub rebuild: Arc<std::sync::atomic::AtomicU64>,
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
    pub fn start(workspace: Workspace) -> Result<Self, String> {
        let workspace = normalized_workspace(workspace);
        let (sender, mut receiver) = channel::unbounded_channel();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopping = stop.clone();
        let observed = Arc::new(Mutex::new(BTreeMap::new()));
        let observed_thread = observed.clone();
        let input_listener: InputListener = Default::default();
        let listener = input_listener.clone();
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
                    let mut state = loop {
                        if stopping.load(std::sync::atomic::Ordering::Acquire) {
                            return;
                        }
                        match typeql_protocol::owner_lock::bounded(
                            std::time::Duration::from_millis(3),
                            || {
                                State::new(
                                    workspace.clone(),
                                    observed_thread.clone(),
                                    rebuild_thread.clone(),
                                )
                            },
                        ) {
                            Ok(mut state) => {
                                state.sender = Some(send.clone());
                                state.input_listener = listener.clone();
                                break state;
                            }
                            Err(CoreError::Busy) => {
                                tokio::time::sleep(std::time::Duration::from_millis(5)).await
                            }
                            Err(error) => {
                                eprintln!("typeql: engine host startup: {error}");
                                return;
                            }
                        }
                    };
                    let mut tick = tokio::time::interval(std::time::Duration::from_millis(5));
                    loop {
                        let message =
                            tokio::select! {message=receiver.recv()=>message,_=tick.tick()=>None};
                        if stopping.load(std::sync::atomic::Ordering::Acquire) {
                            break;
                        }
                        match message {
                            Some(Message::Connect(answer)) => {
                                let _ = answer.send(state.connect(send.clone()));
                            }
                            Some(Message::Bind(session, overlays, builder, isolated, answer)) => {
                                state
                                    .bindings
                                    .push_back((session, overlays, builder, isolated, answer))
                            }
                            Some(Message::Batch(session, calls, answer)) => {
                                state.pending.push_back(Batch {
                                    session,
                                    calls: calls.into(),
                                    replies: Vec::new(),
                                    answer,
                                })
                            }
                            Some(Message::Disconnect(session)) => state.disconnect(session),
                            Some(Message::Invalidate) => state.retire_overlays(),
                            Some(Message::Refresh(workspace, snapshot, answer)) => {
                                state.refreshes.push_back((workspace, snapshot, answer))
                            }
                            Some(Message::Copied(
                                session,
                                key,
                                inputs,
                                path,
                                live,
                                answer,
                                result,
                            )) => {
                                let result = result.and_then(|()| {
                                    state.finish_overlay(session, key, inputs, path.clone(), live)
                                });
                                if result.is_err() {
                                    remove_store(&path);
                                }
                                let _ = answer.send(result);
                            }
                            Some(Message::Stats(answer)) => {
                                let _ = answer.send(Ok(state.stats()));
                            }
                            Some(Message::Stop) => break,
                            None => {}
                        }
                        typeql_protocol::owner_lock::bounded(
                            std::time::Duration::from_millis(3),
                            || state.drive(),
                        );
                    }
                    state.shutdown();
                    while let Ok(message) = receiver.try_recv() {
                        if let Message::Copied(_, _, _, path, live, _, _) = message {
                            drop(live);
                            remove_store(&path);
                        }
                    }
                });
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            sender: sender.clone(),
            _lifetime: Arc::new(Lifetime {
                sender,
                thread: Mutex::new(Some(thread)),
                stop,
            }),
            observed,
            input_listener,
            rebuild,
        })
    }
    pub fn connect(&self) -> Result<Endpoint, String> {
        self.connect_cancellable(|| false)
    }
    pub fn connect_cancellable(&self, cancel: impl Fn() -> bool) -> Result<Endpoint, String> {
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
        overlays: Value,
        builder: bool,
        isolated: bool,
    ) -> mpsc::Receiver<Result<u64, String>> {
        self.bind_query(session, overlays, builder, isolated, 0)
    }
    pub fn bind_query(
        &self,
        session: u64,
        overlays: Value,
        builder: bool,
        isolated: bool,
        pool: u64,
    ) -> mpsc::Receiver<Result<u64, String>> {
        let (send, receive) = mpsc::channel();
        let _ = self.sender.send(Message::Bind(
            session,
            json!({"buffers":overlays,"pool":pool}),
            builder,
            isolated,
            send,
        ));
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
    path: Option<PathBuf>,
    retired: bool,
    context_session: Option<u64>,
    key: Value,
    _live: Option<std::fs::File>,
}
struct Session {
    engine: Option<u64>,
    builder: bool,
    handshake: bool,
    aborted: bool,
    cancel: Arc<std::sync::atomic::AtomicBool>,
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
    sequence: u64,
    calls: u64,
    aborts: u64,
    commits: u64,
    methods: BTreeMap<String, (u64, u64)>,
    observed: Arc<Mutex<BTreeMap<PathBuf, Option<crate::inputs::Stamp>>>>,
    rebuild: Arc<std::sync::atomic::AtomicU64>,
    engine_hash: String,
    snapshot: crate::inputs::Snapshot,
    refreshes: VecDeque<(Workspace, crate::inputs::Snapshot, Answer<()>)>,
    sender: Option<channel::UnboundedSender<Message>>,
    copies: Vec<JoinHandle<()>>,
    input_listener: InputListener,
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
        let engine_hash = typeql_core::ENGINE_HASH.to_owned();
        cleanup_overlays(&workspace.root.join(".typeql/overlays"));
        let saved = Engine::open(workspace.store_path())?;
        let mut state = Self {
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
            observed,
            rebuild,
            engine_hash,
            snapshot,
            refreshes: VecDeque::new(),
            sender: None,
            copies: Vec::new(),
            input_listener: Default::default(),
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
                key: Value::Null,
                _live: None,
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
                let _ = engine.engine.command("abort");
                engine.owner = None;
                self.aborts += 1;
            }
        }
        self.pending.retain(|batch| batch.session != session);
        self.bindings.retain(|binding| binding.0 != session);
        if self.engines.len() > 9 {
            for (id, e) in &mut self.engines {
                if *id != 1 && !self.sessions.values().any(|s| s.engine == Some(*id)) {
                    e.retired = true;
                }
            }
        }
        self.collect();
    }
    fn retire_overlays(&mut self) {
        for (id, engine) in &mut self.engines {
            if *id != 1 {
                engine.retired = true;
            }
        }
        self.collect();
    }
    fn collect(&mut self) {
        for i in (0..self.copies.len()).rev() {
            if self.copies[i].is_finished() {
                let _ = self.copies.swap_remove(i).join();
            }
        }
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
        answer: Answer<u64>,
    ) {
        let Some(entry) = self.sessions.get_mut(&session) else {
            let _ = answer.send(Err("engine session disconnected".into()));
            return;
        };
        entry.builder = builder;
        if builder {
            entry.engine = Some(1);
            let _ = answer.send(Ok(1));
            return;
        }
        let pool = overlays["pool"].as_u64().unwrap_or(0);
        let overlays = overlays["buffers"].clone();
        let inputs = self.inputs(&overlays);
        // Syntax/probe metadata never participates in semantic snapshot identity.
        use sha2::{Digest, Sha256};
        let key = serde_json::to_value(
            inputs
                .overlays
                .iter()
                .map(|(path, source)| {
                    (
                        path,
                        source
                            .as_ref()
                            .map(|text| format!("{:x}", Sha256::digest(text.as_bytes()))),
                    )
                })
                .collect::<BTreeMap<_, _>>(),
        )
        .unwrap();
        let key = json!({"pool":pool,"files":key});
        if isolated {
            for (id, engine) in &mut self.engines {
                if *id != 1 && engine.key["pool"] == pool {
                    engine.retired = true;
                }
            }
            self.collect();
        }
        let available = self
            .engines
            .iter()
            .find(|(id, e)| {
                **id != 1
                    && !e.retired
                    && e.owner.is_none()
                    && !self.sessions.values().any(|s| s.engine == Some(**id))
                    && (e.key == key || same_overlay_paths(&e.key, &key))
                    && !isolated
            })
            .map(|(id, _)| *id);
        if let Some(id) = available {
            let engine = self.engines.get_mut(&id).unwrap();
            let result = (|| {
                if engine.key != key {
                    engine.engine.reset_session();
                    engine
                        .engine
                        .configure_snapshot(inputs, self.snapshot.clone())
                        .map_err(|e| e.to_string())?;
                    engine.key = key;
                    engine.engine.command("begin").map_err(|e| e.to_string())?;
                    engine
                        .engine
                        .request(json!({"operation":"explorer","method":"invalidate"}))
                        .map_err(|e| e.to_string())?;
                    engine.engine.command("commit").map_err(|e| e.to_string())?;
                }
                self.sessions.get_mut(&session).unwrap().engine = Some(id);
                Ok(id)
            })();
            if result.is_err() {
                self.engines.get_mut(&id).unwrap().retired = true;
            }
            let _ = answer.send(result);
            return;
        }
        let directory = self.workspace.root.join(".typeql/overlays");
        let source = self.workspace.store_path();
        let cancel = self.sessions[&session].cancel.clone();
        let sender = self.sender.as_ref().unwrap().clone();
        let task = std::thread::spawn(move || {
            let path = directory.join(format!("{}.redb", uuid::Uuid::new_v4()));
            let created = (|| -> Result<std::fs::File, String> {
                std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
                let live = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create_new(true)
                    .open(format!("{}.live", path.display()))
                    .map_err(|e| e.to_string())?;
                live.lock().map_err(|e| e.to_string())?;
                Ok(live)
            })();
            let live = match created {
                Ok(live) => live,
                Err(error) => {
                    let _ = answer.send(Err(error));
                    return;
                }
            };
            let result = (|| -> Result<(), String> {
                let lock = loop {
                    if cancel.load(std::sync::atomic::Ordering::Acquire) {
                        return Err(crate::worker::REQUEST_CANCELLED.into());
                    }
                    match typeql_protocol::owner_lock::bounded(
                        std::time::Duration::from_millis(5),
                        || typeql_protocol::owner_lock::acquire_read(&source),
                    ) {
                        Ok(lock) => break lock,
                        Err(typeql_protocol::owner_lock::LockError::Busy) => {}
                        Err(e) => return Err(e.to_string()),
                    }
                };
                let result = copy_cancellable(&source, &path, &cancel);
                drop(lock);
                result
            })();
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                drop(live);
                remove_store(&path);
                return;
            }
            if let Err(error) = sender.send(Message::Copied(
                session, key, inputs, path, live, answer, result,
            )) {
                if let Message::Copied(_, _, _, path, live, _, _) = error.0 {
                    drop(live);
                    remove_store(&path);
                }
            }
        });
        self.copies.push(task);
    }
    fn finish_overlay(
        &mut self,
        session: u64,
        key: Value,
        inputs: EngineInputs,
        path: PathBuf,
        live: std::fs::File,
    ) -> Result<u64, String> {
        if !self.sessions.contains_key(&session) {
            return Err("engine session disconnected".into());
        }
        let mut engine = Engine::open(&path).map_err(|e| e.to_string())?;
        engine
            .configure_snapshot(inputs, self.snapshot.clone())
            .map_err(|e| e.to_string())?;
        engine.command("begin").map_err(|e| e.to_string())?;
        engine
            .request(json!({"operation":"explorer","method":"invalidate"}))
            .map_err(|e| e.to_string())?;
        engine.command("commit").map_err(|e| e.to_string())?;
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
                key,
                _live: Some(live),
            },
        );
        self.sessions.get_mut(&session).unwrap().engine = Some(id);
        Ok(id)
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
        self.retire_overlays();
        let inputs = self.inputs(&json!([]));
        let snapshot = self.snapshot.clone();
        self.engines
            .get_mut(&1)
            .unwrap()
            .engine
            .configure_snapshot(inputs, snapshot)
    }
    fn drive(&mut self) {
        // Waiting frames stay in the actor. The socket reader can still report EOF.
        let mut progress = true;
        while progress {
            progress = false;
            if self.engines[&1].owner.is_none() {
                if let Some((workspace, snapshot, answer)) = self.refreshes.pop_front() {
                    let result = self.refresh(workspace.clone(), snapshot.clone());
                    if matches!(result, Err(CoreError::Busy)) {
                        self.refreshes.push_front((workspace, snapshot, answer));
                    } else {
                        let _ = answer.send(result.map_err(|e| e.to_string()));
                        progress = true;
                    }
                }
            }
            for _ in 0..self.bindings.len() {
                let (session, overlays, builder, isolated, answer) =
                    self.bindings.pop_front().unwrap();
                if builder && self.engines[&1].owner.is_some() {
                    self.bindings
                        .push_back((session, overlays, builder, isolated, answer));
                    continue;
                }
                self.bind_engine(session, overlays, builder, isolated, answer);
                progress = true;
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
                    let reply = self.dispatch(batch.session, call.clone());
                    if reply
                        .error
                        .as_ref()
                        .is_some_and(|e| e.code == "database-busy")
                    {
                        batch.calls.push_front(call);
                        break;
                    }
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
        let begin = packet.call["operation"] == "storage" && packet.call["method"] == "begin"
            || self
                .engines
                .get(&packet.engine)
                .is_some_and(|engine| engine.owner.is_none());
        let mut result = self.execute(session, packet);
        if matches!(result, Err(CoreError::Busy)) && !begin {
            if let Some(e) = self.engines.get_mut(&engine) {
                if e.owner == Some(session) {
                    let _ = e.engine.command("abort");
                    e.owner = None;
                }
            }
            if let Some(s) = self.sessions.get_mut(&session) {
                s.aborted = true;
            }
            result = Err(CoreError::Storage(
                "database changed owners during command; retry with a fresh session".into(),
            ));
        }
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
            if reason != "rebind" {
                self.rebuild
                    .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                if let Some(listener) = self.input_listener.lock().unwrap().as_ref() {
                    listener();
                }
            }
            if let Some(s) = self.sessions.get_mut(&session) {
                s.aborted = true;
            }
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
        let boundary = call["operation"] == "storage";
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
        let builder = entry.builder;
        if builder && call["operation"] == "storage" && call["method"] == "file" {
            if let Some(path) = call["path"].as_str() {
                let path = PathBuf::from(path);
                let added = {
                    let mut files = self.observed.lock().unwrap();
                    if files.contains_key(&path) {
                        false
                    } else {
                        files.insert(path.clone(), crate::inputs::Stamp::at(&path));
                        true
                    }
                };
                if added {
                    if let Some(listener) = self.input_listener.lock().unwrap().as_ref() {
                        listener();
                    }
                }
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
            if method != "begin" && method != "abort" && engine.owner != Some(session) {
                return Err("command belongs to another session".into());
            }
            if method == "abort" && engine.owner.is_none() {
                entry.aborted = true;
                return Ok(json!(true));
            }
            let result = engine.engine.command(method);
            if method == "begin" && result.is_ok() {
                engine.owner = Some(session);
            } else if method != "begin" {
                if result.is_err() {
                    let _ = engine.engine.command("abort");
                }
                engine.owner = None;
                entry.aborted = method == "abort" || result.is_err();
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
        let rebind = call["operation"] == "control" && call["method"] == "rebind";
        let result = engine.engine.request(call);
        if !builder
            && (result
                .as_ref()
                .is_err_and(|e| matches!(e, CoreError::Restart(_) | CoreError::Rebind))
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
            if reason != "rebind" {
                self.rebuild
                    .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                if let Some(listener) = self.input_listener.lock().unwrap().as_ref() {
                    listener();
                }
            }
            entry.aborted = true;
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
        for task in self.copies.drain(..) {
            let _ = task.join();
        }
        self.retire_overlays();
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
fn remove_store(path: &std::path::Path) {
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(format!("{}.live", path.display()));
    let _ = std::fs::remove_file(format!("{}.lock", path.display()));
    let _ = std::fs::remove_dir_all(format!("{}.waiters", path.display()));
}
fn copy_cancellable(
    source: &std::path::Path,
    target: &std::path::Path,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<(), String> {
    use std::io::{Read, Write};
    let mut input = std::fs::File::open(source).map_err(|e| e.to_string())?;
    let mut output = std::fs::File::create(target).map_err(|e| e.to_string())?;
    let mut buffer = [0; 64 * 1024];
    loop {
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return Err(crate::worker::REQUEST_CANCELLED.into());
        }
        let n = input.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        output.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
    }
    Ok(())
}
fn same_overlay_paths(a: &Value, b: &Value) -> bool {
    if a["pool"] != b["pool"] {
        return false;
    }
    match (a["files"].as_object(), b["files"].as_object()) {
        (Some(a), Some(b)) => a.keys().eq(b.keys()),
        _ => false,
    }
}

fn cleanup_overlays(directory: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "live") {
            let Ok(live) = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
            else {
                continue;
            };
            if live.try_lock().is_ok() {
                remove_store(&path.with_extension(""));
            }
        } else if path.extension().is_some_and(|ext| ext == "redb")
            && !std::path::Path::new(&format!("{}.live", path.display())).exists()
        {
            // Compatibility cleanup for snapshots created before liveness guards.
            let Ok(lock) = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(format!("{}.lock", path.display()))
            else {
                continue;
            };
            if lock.try_lock().is_ok() {
                remove_store(&path);
            }
        }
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
    let (responses, mut receive) =
        channel::unbounded_channel::<(Codec, tokio::sync::oneshot::Receiver<Vec<Reply>>)>();
    let (closed, mut closure) = tokio::sync::oneshot::channel();
    let writer = tokio::task::spawn_local(async move {
        while let Some((codec, response)) = receive.recv().await {
            let Ok(response) = response.await else {
                break;
            };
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
        client.engine = host
            .bind(client.session, json!([]), false, false)
            .recv()
            .unwrap()
            .unwrap();
        client.command("begin");
        let reply = client.call(json!({"operation":"control","method":"rebind"}));
        assert!(!reply.ok);
        assert_eq!(reply.error.unwrap().code, "binding-pending");
        assert_eq!(host.rebuild.load(std::sync::atomic::Ordering::Acquire), 0);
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
assert(not pcall(N.request,{operation='allocate'}))
assert(not pcall(N.request,{operation='allocate'}))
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
        let rolled_back = client.call(json!({"operation":"allocate"})).value;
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
        assert_eq!(
            client.call(json!({"operation":"allocate"})).value,
            rolled_back
        );
        client.command("commit");
        drop(client);
        drop(host);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn reader(host: &Host, overlays: Value) -> Client {
        let mut client = Client::new(host);
        client.engine = host
            .bind(client.session, overlays, false, false)
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .unwrap();
        client
    }
    #[test]
    fn query_snapshots_do_not_hold_up_other_queries_or_the_saved_writer() {
        let (root, host) = fixture();
        let mut slow = reader(&host, json!([]));
        let mut fast = reader(&host, json!([]));
        let mut builder = Client::new(&host);
        assert_ne!(slow.engine, fast.engine);
        slow.command("begin");
        let _private = slow.call(json!({"operation":"allocate"})).value;
        let start = Instant::now();
        fast.command("begin");
        assert!(fast.call(json!({"operation":"allocate"})).ok);
        fast.command("commit");
        builder.command("begin");
        assert!(builder.call(json!({"operation":"allocate"})).ok);
        builder.command("commit");
        assert!(start.elapsed() < Duration::from_secs(1));
        slow.command("abort");
        drop((slow, fast, builder, host));
        std::fs::remove_dir_all(root).unwrap();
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
    fn overlay_reuses_copy_across_probe_metadata_and_incremental_edits() {
        let (root, host) = fixture();
        let uri = crate::platform::file_uri(&root.join("draft.lua"));
        let first = reader(
            &host,
            json!([{"uri":uri,"source":"return 1","probe_offsets":[1]}]),
        );
        let id = first.engine;
        host.disconnect(first.session);
        drop(first);
        let _ = host.stats().unwrap();
        let second = reader(&host, json!([{"uri":uri,"source":"return 1"}]));
        assert_eq!(second.engine, id);
        host.disconnect(second.session);
        drop(second);
        let _ = host.stats().unwrap();
        let third = reader(&host, json!([{"uri":uri,"source":"return 2"}]));
        assert_eq!(third.engine, id);
        host.disconnect(third.session);
        drop(third);
        host.invalidate_overlays();
        let _ = host.stats().unwrap();
        assert_eq!(
            std::fs::read_dir(root.join(".typeql/overlays"))
                .unwrap()
                .count(),
            0
        );
        drop(host);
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
    fn shutdown_and_connect_remain_cancellable_while_cli_holds_the_store_lock() {
        let (root, host) = fixture();
        let _ = host.stats().unwrap();
        drop(host);
        let store = root.join(".typeql/model.redb");
        let lock = typeql_protocol::owner_lock::acquire(&store).unwrap();
        let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_owned();
        let start = Instant::now();
        let host = Host::start(Workspace {
            root: root.clone(),
            library,
            entrypoint: "project".into(),
        })
        .unwrap();
        assert!(host
            .connect_cancellable(|| start.elapsed() > Duration::from_millis(30))
            .is_err());
        drop(host);
        assert!(start.elapsed() < Duration::from_secs(1));
        drop(lock);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn startup_cleans_dead_snapshots_but_preserves_live_snapshots() {
        let (root, host) = fixture();
        let c = reader(&host, json!([]));
        let directory = root.join(".typeql/overlays");
        let dead = directory.join("dead.redb");
        std::fs::write(&dead, b"abandoned").unwrap();
        std::fs::write(format!("{}.live", dead.display()), b"").unwrap();
        cleanup_overlays(&directory);
        assert!(!dead.exists());
        assert!(std::fs::read_dir(&directory).unwrap().any(|e| e
            .unwrap()
            .path()
            .extension()
            .is_some_and(|x| x == "redb")));
        drop((c, host));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_busy_cli_cannot_block_existing_host_connections_or_disconnects() {
        let (root, host) = fixture();
        let c = Client::new(&host);
        let session = c.session;
        let store = root.join(".typeql/model.redb");
        let (held, ready) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let task = std::thread::spawn(move || {
            let _lock = typeql_protocol::owner_lock::acquire(&store).unwrap();
            held.send(()).unwrap();
            wait.recv().unwrap();
        });
        ready.recv_timeout(Duration::from_secs(3)).unwrap();
        let packet = Call {
            session,
            engine: c.engine,
            call: json!({"operation":"storage","method":"begin"}),
        };
        protocol::write_message(&mut &c.output, &json!([packet])).unwrap();
        let start = Instant::now();
        let endpoint = host.connect().unwrap();
        assert!(host.stats().is_ok());
        host.disconnect(session);
        drop(c);
        drop(endpoint);
        assert!(start.elapsed() < Duration::from_millis(200));
        release.send(()).unwrap();
        task.join().unwrap();
        let mut next = Client::new(&host);
        next.command("begin");
        next.command("commit");
        drop((next, host));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn external_sigkill_rolls_back_without_reopening_the_saved_database() {
        let (root, host) = fixture();
        let mut probe = Client::new(&host);
        probe.command("begin");
        let expected = probe.call(json!({"operation":"allocate"})).value;
        probe.command("abort");
        drop(probe);
        let script = root.join("killed.lua");
        std::fs::write(&script,"local n=require('typeql.native');local id=n.request{operation='allocate'};local f=assert(io.open('allocated','w'));f:write(id);f:close();while true do end").unwrap();
        let endpoint = host.connect().unwrap();
        let engine = host
            .bind(endpoint.session, json!([]), true, false)
            .recv()
            .unwrap()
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
            .stderr(std::process::Stdio::null());
        crate::worker::inherit(&mut command, &endpoint).unwrap();
        let mut child = command.spawn().unwrap();
        drop(command);
        drop(endpoint);
        let deadline = Instant::now() + Duration::from_secs(3);
        while !root.join("allocated").exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let before = host.stats().unwrap();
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

    #[test]
    fn independent_queues_keep_their_own_derived_explorer_state() {
        let (root, host) = fixture();
        let mut a = Client::new(&host);
        a.engine = host
            .bind_query(a.session, json!([]), false, false, 41)
            .recv()
            .unwrap()
            .unwrap();
        let first = a.engine;
        host.disconnect(a.session);
        drop(a);
        let _ = host.stats().unwrap();
        let mut b = Client::new(&host);
        b.engine = host
            .bind_query(b.session, json!([]), false, false, 42)
            .recv()
            .unwrap()
            .unwrap();
        assert_ne!(first, b.engine);
        host.disconnect(b.session);
        drop(b);
        let _ = host.stats().unwrap();
        let mut again = Client::new(&host);
        again.engine = host
            .bind_query(again.session, json!([]), false, false, 41)
            .recv()
            .unwrap()
            .unwrap();
        assert_eq!(again.engine, first);
        drop((again, host));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rebind_replaces_the_old_snapshot_only_in_its_own_queue() {
        let (root, host) = fixture();
        let mut old = Client::new(&host);
        old.engine = host
            .bind_query(old.session, json!([]), false, false, 11)
            .recv()
            .unwrap()
            .unwrap();
        let stale = old.engine;
        host.disconnect(old.session);
        drop(old);
        let _ = host.stats().unwrap();
        let mut other = Client::new(&host);
        other.engine = host
            .bind_query(other.session, json!([]), false, false, 12)
            .recv()
            .unwrap()
            .unwrap();
        let stable = other.engine;
        host.disconnect(other.session);
        drop(other);
        let _ = host.stats().unwrap();
        let mut replacement = Client::new(&host);
        replacement.engine = host
            .bind_query(replacement.session, json!([]), false, true, 11)
            .recv()
            .unwrap()
            .unwrap();
        let fresh = replacement.engine;
        assert_ne!(fresh, stale);
        host.disconnect(replacement.session);
        drop(replacement);
        assert_eq!(host.stats().unwrap()["engines"], 3);
        let mut next = Client::new(&host);
        next.engine = host
            .bind_query(next.session, json!([]), false, false, 11)
            .recv()
            .unwrap()
            .unwrap();
        assert_eq!(next.engine, fresh);
        host.disconnect(next.session);
        drop(next);
        let _ = host.stats().unwrap();
        let mut next_other = Client::new(&host);
        next_other.engine = host
            .bind_query(next_other.session, json!([]), false, false, 12)
            .recv()
            .unwrap()
            .unwrap();
        assert_eq!(next_other.engine, stable);
        drop((next_other, host));
        std::fs::remove_dir_all(root).unwrap();
    }
}
