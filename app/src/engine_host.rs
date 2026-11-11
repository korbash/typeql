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

type InputListener = Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>;
type Answer<T> = mpsc::Sender<Result<T, String>>;
type Published = Arc<RwLock<Publications>>;
#[derive(Default)]
struct Publications {
    models: BTreeMap<u64, typeql_core::PublishedModel>,
    // Input signals survive every publication, including an older wave that
    // finishes after a newer edit. The publication lock orders both operations.
    buffers: BTreeMap<u64, std::collections::HashMap<String, Option<String>>>,
    environment: BTreeMap<u64, Value>,
    versions: BTreeMap<u64, Arc<Mutex<Option<std::collections::HashMap<String, Option<String>>>>>>,
}
impl std::ops::Deref for Publications {
    type Target = BTreeMap<u64, typeql_core::PublishedModel>;
    fn deref(&self) -> &Self::Target {
        &self.models
    }
}
impl Publications {
    fn insert(&mut self, pool: u64, model: typeql_core::PublishedModel) {
        self.models.insert(pool, model);
    }
    fn remove(&mut self, pool: &u64) {
        self.models.remove(pool);
        self.buffers.remove(pool);
        self.environment.remove(pool);
        self.versions.remove(pool);
    }
    fn clear(&mut self) {
        self.models.clear();
    }
}
fn normalized_workspace(mut workspace: Workspace) -> Workspace {
    workspace.root = PathBuf::from(crate::platform::normalized(&workspace.root));
    workspace.library = PathBuf::from(crate::platform::normalized(&workspace.library));
    workspace
}
enum Message {
    Connect(Answer<Endpoint>),
    Bind(u64, Value, bool, bool, Answer<u64>),
    Script(u64, Value, Answer<u64>),
    Batch(u64, Vec<Call>, tokio::sync::oneshot::Sender<Vec<Reply>>),
    Disconnect(u64),
    Quiesce(u64, Answer<()>),
    ReleasePool(u64),
    ReadyDefinition(u64, Value, PathBuf, u64, String, Answer<Value>),
    Invalidate,
    BuilderWait,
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
    read_preparing: Arc<std::sync::atomic::AtomicU64>,
    sender: channel::UnboundedSender<Message>,
    _lifetime: Option<Arc<Lifetime>>,
    remote: Option<crate::workspace_owner::Client>,
    pub observed: Arc<Mutex<BTreeMap<PathBuf, Option<crate::inputs::Stamp>>>>,
    pub context_inputs: Arc<Mutex<BTreeMap<String, std::collections::BTreeSet<PathBuf>>>>,
    pub input_listener: InputListener,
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
            read_preparing: Default::default(),
            sender,
            _lifetime: None,
            remote: Some(client),
            observed: Default::default(),
            context_inputs: Default::default(),
            input_listener: Default::default(),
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
        let observed = Arc::new(Mutex::new(BTreeMap::new()));
        let observed_thread = observed.clone();
        let context_inputs = Arc::new(Mutex::new(BTreeMap::new()));
        let context_inputs_thread = context_inputs.clone();
        let input_listener: InputListener = Default::default();
        let listener = input_listener.clone();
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
                    let mut state=match State::new(workspace,observed_thread,model_inputs) {
                        Ok(mut state)=>{state.input_listener=listener;state.context_inputs=context_inputs_thread;state.published=read_models;state.published.write().unwrap().insert(0,state.engines[&1].engine.published().unwrap());state},
                        Err(error)=>{let _=initialized.send(Err(error.to_string()));return;}
                    };
                    if initialized.send(Ok(())).is_err(){state.shutdown();return;}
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
                            Some(Message::Bind(session, overlays, builder, isolated, answer)) => {
                                state
                                    .bindings
                                    .push_back((session, overlays, builder, isolated, answer))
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
                            Some(Message::ReleasePool(pool))=>state.release_pool(pool),
                            Some(Message::ReadyDefinition(pool,buffers,path,offset,name,answer))=>{let _=answer.send(state.ready_definition(pool,buffers,path,offset,&name));}
                            Some(Message::Invalidate) => state.retire_overlays(),
                            Some(Message::BuilderWait) => state.builder_waits += 1,
                            Some(Message::Refresh(workspace, snapshot, answer)) => {
                                state.refreshes.push_back((workspace, snapshot, answer))
                            }
                            Some(Message::Stats(answer)) => {
                                let mut stats=state.stats();stats["saved_script_reserved"]=json!(state.sessions.values().any(|session|session.script));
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
        match ready.recv().map_err(|e| e.to_string())? {
            Ok(()) => {}
            Err(error) => {
                let _ = thread.join();
                return Err(error);
            }
        }
        Ok(Self {
            published,
            read_preparing: Default::default(),
            sender: sender.clone(),
            _lifetime: Some(Arc::new(Lifetime {
                sender,
                thread: Mutex::new(Some(thread)),
                stop,
            })),
            remote: None,
            observed,
            context_inputs,
            input_listener,
        })
    }
    /// Never enters the actor mailbox. The database supplies an independent
    /// read transaction even while a recipe holds the writer transaction.
    pub(crate) fn record_builder_wait(&self) {
        let _ = self.sender.send(Message::BuilderWait);
    }
    pub(crate) fn signal_buffers(&self, pool: u64, buffers: Value) -> Result<(), String> {
        if let Some(remote) = &self.remote {
            return remote
                .call(
                    "context_inputs_changed",
                    json!({"pool":pool,"buffers":buffers}),
                )
                .map(|_| ());
        }
        let provided: std::collections::HashMap<String, Option<String>> = buffers
            .get("buffers")
            .unwrap_or(&buffers)
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|buffer| {
                let uri = buffer["uri"].as_str()?;
                let canonical = crate::platform::canonical_uri(uri).unwrap_or_else(|_| uri.into());
                let path = crate::platform::uri_path(&canonical).ok()?;
                Some((
                    crate::platform::normalized(&path),
                    buffer["source"].as_str().map(str::to_owned),
                ))
            })
            .collect();
        // Tokenize only supplied open buffers, outside the publication lock.
        let versions = provided
            .iter()
            .filter_map(|(path, source)| {
                source.as_deref().map(|source| {
                    (
                        path.clone(),
                        Some(typeql_protocol::lua::fingerprint(source)),
                    )
                })
            })
            .collect::<std::collections::HashMap<_, _>>();
        let input_versions = self
            .published
            .write()
            .unwrap()
            .versions
            .entry(pool)
            .or_default()
            .clone();
        let mut input_guard = input_versions.lock().unwrap();
        let previous = self
            .published
            .read()
            .unwrap()
            .buffers
            .get(&pool)
            .cloned()
            .unwrap_or_default();
        let mut active = if buffers["changed"] == true {
            previous.clone()
        } else {
            Default::default()
        };
        let mut changed = provided.clone();
        for (path, source) in provided {
            if source.is_some() {
                active.insert(path, source);
            } else {
                active.remove(&path);
                changed.insert(path.clone(), std::fs::read_to_string(&path).ok());
            }
        }
        if buffers["changed"] != true {
            for path in previous.keys().filter(|path| !active.contains_key(*path)) {
                changed
                    .entry(path.clone())
                    .or_insert_with(|| std::fs::read_to_string(path).ok());
            }
        }
        let current = input_guard.get_or_insert_with(Default::default);
        current.retain(|path, _| active.contains_key(path));
        current.extend(versions);
        let model = {
            let mut models = self.published.write().unwrap();
            models.buffers.insert(pool, active);
            if !buffers["environment"].is_null() {
                models
                    .environment
                    .insert(pool, buffers["environment"].clone());
            }
            models
                .get(&pool)
                .cloned()
                .or_else(|| models.get(&0).map(typeql_core::PublishedModel::detached))
        };
        drop(input_guard);
        let mut model = model;
        while let Some(mut signaled) = model {
            signaled
                .invalidate_environment(&buffers["environment"]["hashes"])
                .map_err(|e| e.to_string())?;
            signaled
                .invalidate_inputs(changed.clone())
                .map_err(|e| e.to_string())?;
            let mut models = self.published.write().unwrap();
            if let Some(current) = models.models.get_mut(&pool) {
                if current.shares_backend(&signaled) {
                    current.accept_signal();
                    break;
                }
                model = Some(current.clone());
            } else {
                models.models.insert(pool, signaled);
                break;
            }
        }
        Ok(())
    }
    pub(crate) fn read_model(&self, pool: u64, mut request: Value) -> Result<Value, String> {
        if let Some(remote) = &self.remote {
            request["pool"] = json!(pool);
            return remote.call("read_model", request);
        }
        let (mut model, fallback, base, buffers, environment) = {
            // Applying an input signal can walk a large reverse graph while
            // holding the publication lock. Readers report preparing instead
            // of waiting for that writer and exhausting an RPC deadline.
            let models = match self.published.try_read() {
                Ok(models) => models,
                Err(std::sync::TryLockError::WouldBlock) => {
                    self.read_preparing
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    return Ok(typeql_core::PublishedModel::preparing());
                }
                Err(error) => return Err(error.to_string()),
            };
            let model = models.get(&pool).or_else(|| models.get(&0));
            if request["kind"] == "explorer" && model.is_some_and(|m| m.shares_saved_inputs()) {
                (
                    model.cloned(),
                    models.get(&0).cloned(),
                    models.get(&0).cloned(),
                    models.buffers.get(&pool).cloned().unwrap_or_default(),
                    models
                        .environment
                        .get(&pool)
                        .cloned()
                        .unwrap_or(Value::Null),
                )
            } else {
                (
                    model.cloned(),
                    None,
                    models.get(&0).cloned(),
                    models.buffers.get(&pool).cloned().unwrap_or_default(),
                    models
                        .environment
                        .get(&pool)
                        .cloned()
                        .unwrap_or(Value::Null),
                )
            }
        };
        if request["buffers"].is_null() {
            request["buffers"] = json!(buffers
                .iter()
                .map(|(path, source)| json!({"path":path,"source":source}))
                .collect::<Vec<_>>());
        }
        if pool != 0 {
            if let Some(base) = base {
                if model
                    .as_ref()
                    .is_some_and(|m| m.base_revision() != base.base_revision())
                {
                    // Adopt the new base in this context's reader/worker queue.
                    // The collector only publishes its own snapshot.
                    let mut fresh = base.detached();
                    fresh
                        .invalidate_environment(&environment["hashes"])
                        .map_err(|e| e.to_string())?;
                    fresh
                        .invalidate_inputs(buffers)
                        .map_err(|e| e.to_string())?;
                    let mut models = self.published.write().unwrap();
                    if let Some(current) = models
                        .get(&pool)
                        .filter(|m| m.base_revision() == base.base_revision())
                    {
                        model = Some(current.clone());
                    } else {
                        models.models.insert(pool, fresh.clone());
                        model = Some(fresh);
                    }
                }
            }
        }
        let mut result = match model {
            Some(model) => model.query(&request).map_err(|e| e.to_string()),
            None => Ok(typeql_core::PublishedModel::preparing()),
        };
        if result
            .as_ref()
            .is_ok_and(|v| v["freshness"]["state"] == "preparing")
        {
            if let Some(model) = fallback {
                result = model.query(&request).map_err(|e| e.to_string());
            }
        }
        if result
            .as_ref()
            .is_ok_and(|v| v["freshness"]["state"] == "preparing")
        {
            self.read_preparing
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        result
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
        overlays: Value,
        builder: bool,
        isolated: bool,
    ) -> mpsc::Receiver<Result<u64, String>> {
        self.bind_query(session, overlays, builder, isolated, 0)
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
    pub fn bind_query(
        &self,
        session: u64,
        overlays: Value,
        builder: bool,
        isolated: bool,
        pool: u64,
    ) -> mpsc::Receiver<Result<u64, String>> {
        self.bind_query_environment(session, overlays, builder, isolated, pool, Value::Null)
    }
    pub fn bind_query_environment(
        &self,
        session: u64,
        overlays: Value,
        builder: bool,
        isolated: bool,
        pool: u64,
        environment: Value,
    ) -> mpsc::Receiver<Result<u64, String>> {
        let (send, receive) = mpsc::channel();
        let environment = if environment["provider"].is_object() {
            match self.environment_projection(&environment) {
                Ok(value) => value,
                Err(error) => {
                    let _ = send.send(Err(error));
                    return receive;
                }
            }
        } else {
            environment
        };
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
                let result=remote.call("bind",json!({"session":session,"buffers":overlays,"builder":builder,"isolated":isolated,"pool":pool,"environment":environment})).and_then(|v|v.as_u64().ok_or_else(||"Invalid engine binding".into()));
                let _ = send.send(result);
            });
            return receive;
        }
        let _ = self.sender.send(Message::Bind(
            session,
            json!({"buffers":overlays,"pool":pool,"environment":environment}),
            builder,
            isolated,
            send,
        ));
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
    pub(crate) fn bind_context(
        &self,
        session: u64,
        buffers: Value,
        isolated: bool,
        pool: u64,
        environment: Value,
    ) -> mpsc::Receiver<Result<u64, String>> {
        let (send, receive) = mpsc::channel();
        let _ = self.sender.send(Message::Bind(
            session,
            json!({"buffers":buffers,"pool":pool,"environment":environment}),
            false,
            isolated,
            send,
        ));
        receive
    }
    pub fn release_pool(&self, pool: u64) {
        if let Some(remote) = &self.remote {
            let _ = remote.call("release_pool", json!({"pool":pool}));
        } else {
            let _ = self.sender.send(Message::ReleasePool(pool));
        }
    }
    pub fn ready_definition(
        &self,
        pool: u64,
        buffers: Value,
        path: PathBuf,
        offset: u64,
        name: &str,
    ) -> Result<Value, String> {
        if let Some(remote) = &self.remote {
            return remote.call(
                "definition",
                json!({"pool":pool,"buffers":buffers,"path":path,"offset":offset,"name":name}),
            );
        }
        let (send, receive) = mpsc::channel();
        self.sender
            .send(Message::ReadyDefinition(
                pool,
                buffers,
                path,
                offset,
                name.into(),
                send,
            ))
            .map_err(|e| e.to_string())?;
        receive.recv().map_err(|e| e.to_string())?
    }
    pub fn invalidate_overlays(&self) {
        if self.remote.is_some() {
            return;
        }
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
        if let Some(remote) = &self.remote {
            return remote.call("stats", Value::Null);
        }
        let (send, receive) = mpsc::channel();
        self.sender
            .send(Message::Stats(send))
            .map_err(|e| e.to_string())?;
        let mut stats = receive
            .recv_timeout(std::time::Duration::from_secs(3))
            .map_err(|e| e.to_string())??;
        stats["preparing_replies"] = json!(
            stats["preparing_replies"].as_u64().unwrap_or(0)
                + self
                    .read_preparing
                    .load(std::sync::atomic::Ordering::Relaxed)
        );
        Ok(stats)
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
    path: Option<PathBuf>,
    retired: bool,
    context_session: Option<u64>,
    key: Value,
    _live: Option<std::fs::File>,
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
    recipe_entered: bool,
    publish: bool,
}
impl Session {
    fn observed(&self) -> Value {
        json!({"files":self.files,"file_modes":self.file_modes,"environment":self.environment,"recipe_entered":self.recipe_entered})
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
    bindings: VecDeque<(u64, Value, bool, bool, Answer<u64>)>,
    sequence: u64,
    calls: u64,
    aborts: u64,
    preparing_replies: u64,
    builder_waits: u64,
    commits: u64,
    methods: BTreeMap<String, (u64, u64)>,
    source_digests: BTreeMap<(String, bool), (Option<String>, Option<String>)>,
    observed: Arc<Mutex<BTreeMap<PathBuf, Option<crate::inputs::Stamp>>>>,
    context_inputs: Arc<Mutex<BTreeMap<String, std::collections::BTreeSet<PathBuf>>>>,
    engine_hash: String,
    snapshot: crate::inputs::Snapshot,
    refreshes: VecDeque<(Workspace, crate::inputs::Snapshot, Answer<()>)>,
    scripts: VecDeque<(u64, Value, Answer<u64>)>,
    snapshot_base: Option<Arc<typeql_core::EngineSnapshot>>,
    read_snapshots: u64,
    read_snapshot_ns: u64,
    pinned: std::collections::HashSet<u64>,
    input_listener: InputListener,
}
impl State {
    fn script(&mut self, session: u64, environment: Value) -> Result<u64, String> {
        if !self.sessions.contains_key(&session) {
            return Err("Client context closed".into());
        }
        if self.workspace.store_path() != std::path::Path::new(":memory:") {
            self.ensure_snapshot()?;
            let mut inputs = self.inputs(&json!([]));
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
            engine.context_session = Some(session);
            engine.engine.command("begin").map_err(|e| e.to_string())?;
            engine.owner = Some(session);
            let entry = self.sessions.get_mut(&session).unwrap();
            entry.engine = Some(1);
            entry.script = true;
            return Ok(1);
        }
        let mut engine = Engine::memory().map_err(|e| e.to_string())?;
        let mut inputs = self.inputs(&json!([]));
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
                path: None,
                retired: true,
                context_session: None,
                key: Value::Null,
                _live: None,
            },
        );
        self.sessions.get_mut(&session).unwrap().engine = Some(id);
        Ok(id)
    }
    fn inputs(&self, overlays: &Value) -> EngineInputs {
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
        self.engines[&1].owner.is_none() && !self.sessions.values().any(|session| session.script)
    }
    fn script_available(&self) -> bool {
        self.saved_available()
            && !self
                .sessions
                .values()
                .any(|session| session.engine == Some(1))
    }
    fn new(
        workspace: Workspace,
        observed: Arc<Mutex<BTreeMap<PathBuf, Option<crate::inputs::Stamp>>>>,
        model_inputs: Option<Value>,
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
            preparing_replies: 0,
            builder_waits: 0,
            commits: 0,
            methods: BTreeMap::new(),
            source_digests: BTreeMap::new(),
            observed,
            context_inputs: Default::default(),
            engine_hash,
            snapshot,
            refreshes: VecDeque::new(),
            scripts: VecDeque::new(),
            snapshot_base: None,
            read_snapshots: 0,
            read_snapshot_ns: 0,
            pinned: Default::default(),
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
                script: false,
                handshake: false,
                aborted: false,
                cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                files: BTreeMap::new(),
                file_modes: BTreeMap::new(),
                environment: BTreeMap::new(),
                recipe_entered: false,
                publish: true,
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
        self.context_inputs
            .lock()
            .unwrap()
            .remove(&format!("session:{session}"));
        if let Some(entry) = self.sessions.remove(&session) {
            if entry.recipe_entered || !entry.files.is_empty() || !entry.environment.is_empty() {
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
                let _ = engine.engine.command("abort");
                engine.owner = None;
                self.aborts += 1;
            }
        }
        self.pending.retain(|batch| batch.session != session);
        self.bindings.retain(|binding| binding.0 != session);
        self.scripts.retain(|script| script.0 != session);
        if self.engines.len() > 9 {
            for (id, e) in &mut self.engines {
                if *id != 1
                    && !self.pinned.contains(&e.key["pool"].as_u64().unwrap_or(0))
                    && !self.sessions.values().any(|s| s.engine == Some(*id))
                {
                    e.retired = true;
                }
            }
        }
        self.collect();
    }
    fn retire_overlays(&mut self) {
        self.snapshot_base = None;
        for (id, engine) in &mut self.engines {
            if *id != 1
                && !self
                    .pinned
                    .contains(&engine.key["pool"].as_u64().unwrap_or(0))
            {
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
    fn release_pool(&mut self, pool: u64) {
        self.published.write().unwrap().remove(&pool);
        self.context_inputs
            .lock()
            .unwrap()
            .remove(&format!("pool:{pool}"));
        self.pinned.remove(&pool);
        for (id, engine) in &mut self.engines {
            if *id != 1 && engine.key["pool"] == pool {
                engine.retired = true;
            }
        }
        self.collect();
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
            // Capture the committed base before the saved writer begins. New
            // independent document contexts can read it during a long build.
            let result = (|| {
                let mut inputs = self.inputs(&json!([]));
                Self::client_environment(&mut inputs, &overlays["environment"]);
                self.engines
                    .get_mut(&1)
                    .unwrap()
                    .engine
                    .configure_snapshot(inputs, self.snapshot.clone())
                    .map_err(|e| e.to_string())?;
                self.published.write().unwrap().insert(
                    0,
                    self.engines[&1]
                        .engine
                        .published()
                        .map_err(|e| e.to_string())?,
                );
                self.ensure_snapshot()?;
                Ok(1)
            })();
            let _ = answer.send(result);
            return;
        }
        let pool = overlays["pool"].as_u64().unwrap_or(0);
        if pool != 0 {
            self.pinned.insert(pool);
        }
        let environment = overlays["environment"].clone();
        let overlays = overlays["buffers"].clone();
        let mut inputs = self.inputs(&overlays);
        Self::client_environment(&mut inputs, &environment);
        inputs.failure_context = format!("pool:{pool}");
        inputs
            .environment
            .insert("TYPEQL_ENGINE_SESSION".into(), session.to_string());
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
        let key = json!({"pool":pool,"files":key,"environment":environment});
        if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
            eprintln!(
                "typeql-bind: session={session} pool={pool} files={}",
                key["files"]
            );
        }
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
            .filter(|(id, e)| {
                **id != 1
                    && !e.retired
                    && e.owner.is_none()
                    && !self
                        .sessions
                        .iter()
                        .any(|(other, s)| *other != session && s.engine == Some(**id))
                    && e.key["pool"] == key["pool"]
                    && !self.context_reverted(&e.key, &key, &inputs)
                    && !isolated
            })
            .max_by_key(|(id, _)| **id)
            .map(|(id, _)| *id);
        if let Some(id) = available {
            let engine = self.engines.get_mut(&id).unwrap();
            let result = (|| {
                engine
                    .engine
                    .reset_context_base()
                    .map_err(|e| e.to_string())?;
                engine
                    .engine
                    .configure_snapshot(inputs, self.snapshot.clone())
                    .map_err(|e| e.to_string())?;
                if engine.key != key {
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
        let result = (|| {
            self.ensure_snapshot()?;
            self.finish_overlay(session, key, inputs)
        })();
        let _ = answer.send(result);
    }
    fn ensure_snapshot(&mut self) -> Result<(), String> {
        if self.snapshot_base.is_none() {
            let started = Instant::now();
            self.snapshot_base = Some(
                self.engines[&1]
                    .engine
                    .snapshot()
                    .map_err(|e| e.to_string())?,
            );
            self.read_snapshots += 1;
            self.read_snapshot_ns += started.elapsed().as_nanos() as u64;
        }
        Ok(())
    }
    // A reverted input must discard models computed from its former draft.
    // Ordinary edits retain the incremental context layer.
    fn context_reverted(&self, previous: &Value, next: &Value, inputs: &EngineInputs) -> bool {
        previous["files"].as_object().is_some_and(|files| {
            files.iter().any(|(path, old)| {
                next["files"].get(path).is_none_or(|value| {
                    value != old
                        && inputs.overlays.get(path).is_some_and(|source| {
                            source
                                .as_deref()
                                .map(typeql_protocol::lua::fingerprint)
                                .as_deref()
                                == self
                                    .snapshot
                                    .files
                                    .get(std::path::Path::new(path))
                                    .and_then(|file| file.semantic_hash.as_deref())
                        })
                })
            })
        })
    }
    fn finish_overlay(
        &mut self,
        session: u64,
        key: Value,
        inputs: EngineInputs,
    ) -> Result<u64, String> {
        if !self.sessions.contains_key(&session) {
            return Err("engine session disconnected".into());
        }
        if self.engines.len() > 64 {
            return Err("Active context layer limit exceeded (64)".into());
        }
        let same_pool = self
            .engines
            .iter()
            .filter(|(id, owned)| {
                **id != 1
                    && !owned.retired
                    && owned.owner.is_none()
                    && owned.key["pool"] == key["pool"]
                    && !self.context_reverted(&owned.key, &key, &inputs)
            })
            .max_by_key(|(id, _)| **id)
            .map(|(id, _)| *id);
        let shared = same_pool.or_else(|| {
            self.engines
                .iter()
                .find(|(id, owned)| {
                    **id != 1
                        && !owned.retired
                        && owned.owner.is_none()
                        && owned.key["files"] == key["files"]
                        && owned.key["environment"] == key["environment"]
                })
                .map(|(id, _)| *id)
        });
        let mut engine = match shared {
            Some(id) => {
                let owned = self.engines.get_mut(&id).unwrap();
                owned
                    .engine
                    .reset_context_base()
                    .map_err(|e| e.to_string())?;
                owned.engine.fork_context()
            }
            None => Engine::overlay(
                self.snapshot_base
                    .clone()
                    .ok_or("Missing immutable snapshot_base")?,
                &self.workspace.root,
            ),
        }
        .map_err(|e| e.to_string())?;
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
        let pool = key["pool"].as_u64().unwrap_or(0);
        self.published
            .write()
            .unwrap()
            .models
            .entry(pool)
            .or_insert(engine.published().map_err(|e| e.to_string())?);
        self.engines.insert(
            id,
            OwnedEngine {
                engine,
                owner: None,
                path: None,
                retired: false,
                context_session: None,
                key,
                _live: None,
            },
        );
        self.sessions.get_mut(&session).unwrap().engine = Some(id);
        // Bound readers retain their previous engine until disconnect.
        for (previous, owned) in &mut self.engines {
            if *previous != id
                && *previous != 1
                && owned.key["pool"] == pool
                && owned.owner.is_none()
            {
                owned.retired = true;
            }
        }
        self.collect();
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
            .configure_snapshot(inputs, snapshot)?;
        self.published
            .write()
            .unwrap()
            .insert(0, self.engines[&1].engine.published()?);
        Ok(())
    }
    fn ready_definition(
        &mut self,
        pool: u64,
        buffers: Value,
        path: PathBuf,
        offset: u64,
        name: &str,
    ) -> Result<Value, String> {
        use sha2::{Digest, Sha256};
        let files = serde_json::to_value(
            self.inputs(&buffers)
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
        .map_err(|e| e.to_string())?;
        let Some((_, owned)) = self.engines.iter_mut().find(|(id, owned)| {
            **id != 1
                && !owned.retired
                && owned.owner.is_none()
                && owned.key["pool"] == pool
                && owned.key["files"] == files
        }) else {
            return Ok(Value::Null);
        };
        let engine = &mut owned.engine;
        let result = (|| {
            engine.command("begin")?;
            let result =
                match engine.lexical_object(&crate::platform::normalized(&path), offset, name)? {
                    Some(id) => engine.declaration_location(id)?,
                    None => None,
                };
            engine.command("commit")?;
            Ok::<_, CoreError>(result)
        })();
        match result {
            Ok(Some(location)) if location.line > 0 => {
                let position = json!({"line":location.line-1,"character":0});
                Ok(
                    json!({"uri":crate::platform::file_uri(std::path::Path::new(&location.path)),"range":{"start":position,"end":position}}),
                )
            }
            Ok(_) => Ok(Value::Null),
            Err(error) => {
                let _ = engine.command("abort");
                if matches!(error, CoreError::InputConflict(_)) {
                    Ok(Value::Null)
                } else {
                    Err(error.to_string())
                }
            }
        }
    }
    fn runnable(&self) -> bool {
        self.saved_available() && (!self.refreshes.is_empty() || !self.bindings.is_empty())
            || self.script_available() && !self.scripts.is_empty()
            || self.snapshot_base.is_some() && self.bindings.iter().any(|binding| !binding.2)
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
                let (session, overlays, builder, isolated, answer) =
                    self.bindings.pop_front().unwrap();
                if builder && !self.saved_available() {
                    self.bindings
                        .push_back((session, overlays, builder, isolated, answer));
                    continue;
                }
                self.bind_engine(session, overlays, builder, isolated, answer);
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
        let trace = std::env::var_os("TYPEQL_STORAGE_TRACE").is_some();
        let result = self.execute(session, packet);
        let ns = start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        if trace && ns >= 100_000_000 {
            eprintln!("typeql-call: engine={engine} method={key} elapsed_ns={ns}");
        }
        let entry = self.methods.entry(key).or_default();
        entry.0 += 1;
        entry.1 += ns;
        let mut reply = match result {
            Ok(value) => Reply::value(value, ns),
            Err(error) => {
                if error == CoreError::Preparing {
                    self.preparing_replies += 1;
                }
                Reply::failure(error.code(), error.to_string(), ns)
            }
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
        if packet.engine == 1
            && packet.call["operation"] == "storage"
            && packet.call["method"] == "commit"
        {
            self.snapshot_base = None;
        }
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
        if call["operation"] == "transport" && call["method"] == "publication" {
            entry.publish = call["complete"] != false;
            return Ok(json!(true));
        }
        let boundary = call["operation"] == "storage";
        if boundary && call["method"] == "recipe_enter" {
            entry.recipe_entered = true;
            return Ok(json!(true));
        }
        if boundary && matches!(call["method"].as_str(), Some("file" | "file_bytes")) {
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
                        call["loaded_source"].as_str().or(call["overlay"].as_str())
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
        let builder = entry.builder;
        if !builder && boundary && matches!(call["method"].as_str(), Some("file" | "file_bytes")) {
            if let Some(path) = call["path"].as_str() {
                let pool = self
                    .engines
                    .get(&packet.engine)
                    .and_then(|engine| engine.key["pool"].as_u64())
                    .unwrap_or(0);
                let owner = if pool == 0 {
                    format!("session:{session}")
                } else {
                    format!("pool:{pool}")
                };
                self.context_inputs
                    .lock()
                    .unwrap()
                    .entry(owner)
                    .or_default()
                    .insert(PathBuf::from(path));
            }
        }
        if builder && boundary && matches!(call["method"].as_str(), Some("file" | "file_bytes")) {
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
            if engine.key["pool"].as_u64().unwrap_or(0) == 0 {
                engine.engine.reset_runtime();
            } else {
                engine.engine.reset_query_runtime();
            }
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
            if method == "begin" && engine.owner.is_none() && packet.engine != 1 {
                engine.engine.reset_context_base()?;
            }
            // Serialize acceptance of a context publication with delivery of
            // new input versions. Readers have no revision barrier.
            let input_versions = if method == "commit" && packet.engine != 1 {
                Some(
                    self.published
                        .write()
                        .unwrap()
                        .versions
                        .entry(engine.key["pool"].as_u64().unwrap_or(0))
                        .or_default()
                        .clone(),
                )
            } else {
                None
            };
            let input_guard = input_versions.as_ref().map(|v| v.lock().unwrap());
            let result = if let Some(latest) = input_guard.as_ref().and_then(|guard| guard.as_ref())
            {
                engine
                    .engine
                    .validate_context_inputs(latest)
                    .and_then(|()| engine.engine.command(method))
            } else {
                engine.engine.command(method)
            };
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
            if method == "commit" && result.is_ok() {
                let engine = &self.engines[&packet.engine];
                let pool = if packet.engine == 1 {
                    0
                } else {
                    engine.key["pool"].as_u64().unwrap_or(0)
                };
                let mut model = engine.engine.published()?;
                let mut published = self.published.write().unwrap();
                if let Some(previous) = published.get(&pool) {
                    model.preserve_explorer(previous);
                }
                published.insert(pool, model);
            }
            return result.map(|()| json!(true));
        }
        // Command counters can be read after commit without opening a new
        // implicit command and resetting the just-completed request's stats.
        if engine.owner.is_none() && call["operation"] == "storage" && call["method"] == "stats" {
            return engine.engine.request(call);
        }
        if engine.owner.is_none()
            && call["operation"] == "storage"
            && call["method"] == "module_version"
        {
            return engine
                .engine
                .published()?
                .query(&json!({"kind":"module_version","id":call["id"]}));
        }
        if engine.owner.is_none() {
            if packet.engine != 1 {
                engine.engine.reset_context_base()?;
            }
            engine.engine.command("begin")?;
            engine.owner = Some(session);
        }
        if packet.notification {
            engine.engine.notification(call)
        } else {
            engine.engine.request(call)
        }
    }
    fn stats(&self) -> Value {
        json!({"contexts":self.engines.iter().filter(|(id,_)|**id!=1).map(|(id,e)|json!({"engine":id,"pool":e.key["pool"],"bytes":e.engine.overlay_bytes(),"records":e.engine.overlay_records()})).collect::<Vec<_>>(),"preparing_replies":self.preparing_replies,"builder_waits":self.builder_waits,"snapshot_copies":0,"read_snapshots":self.read_snapshots,"read_snapshot_ns":self.read_snapshot_ns,"snapshot_base_bytes":self.snapshot_base.as_ref().map_or(0,|s|s.bytes()),"private_bytes":self.engines.values().map(|e|e.engine.overlay_bytes()).sum::<u64>(),"calls":self.calls,"commits":self.commits,"aborts":self.aborts,"sessions":self.sessions.len(),"engines":self.engines.len(),"database_opens":self.engines.values().map(|e|e.engine.database_opens()).sum::<u64>(),"saved_database_opens":self.engines[&1].engine.database_opens(),"methods":self.methods})
    }
    fn shutdown(&mut self) {
        self.published.write().unwrap().clear();
        let sessions: Vec<_> = self.sessions.keys().copied().collect();
        for session in sessions {
            self.disconnect(session);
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
    #[test]
    #[ignore = "controlled context creation measurement"]
    fn context_creation_measurement() {
        let (root, host) = fixture();
        let mut writer = Client::new(&host);
        writer.command("begin");
        for _ in 0..1024 {
            let id = writer.call(json!({"operation":"allocate"})).value;
            assert!(writer.call(json!({"operation":"storage","method":"definition_put","id":id,"definition":{"kind":"Literal","value":"x".repeat(1024)}})).ok);
        }
        writer.command("commit");
        drop(writer);
        let started = Instant::now();
        let clients: Vec<_> = (0..4).map(|_| reader(&host, json!([]))).collect();
        let elapsed = started.elapsed().as_secs_f64() * 1000.;
        let mut bytes = 0;
        for entry in std::fs::read_dir(root.join(".typeql/overlays"))
            .into_iter()
            .flatten()
        {
            let entry = entry.unwrap();
            if entry.path().extension().is_some_and(|ext| ext == "redb") {
                use std::os::unix::fs::MetadataExt;
                bytes += entry.metadata().unwrap().blocks() * 512;
            }
        }
        eprintln!(
            "context-benchmark: four_contexts_ms={elapsed:.3} physical_bytes={bytes} stats={}",
            host.stats().unwrap()
        );
        drop((clients, host));
        std::fs::remove_dir_all(root).unwrap();
    }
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
    fn disk_context_copies(root: &std::path::Path) -> usize {
        std::fs::read_dir(root.join(".typeql/overlays"))
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|p| p.path().extension().is_some_and(|e| e == "redb"))
            .count()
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
    fn reverting_buffers_does_not_accumulate_unbound_context_layers() {
        let (root, host) = fixture();
        let mut client = Client::new(&host);
        let path = root.join("draft.lua");
        for _ in 0..70 {
            for buffers in [
                json!([{"uri":crate::platform::file_uri(&path),"source":"return 1"}]),
                json!([]),
            ] {
                client.engine = host
                    .bind_query(client.session, buffers, false, false, 42)
                    .recv()
                    .unwrap()
                    .unwrap();
            }
        }
        let contexts = host.stats().unwrap()["contexts"].as_array().unwrap().len();
        assert!(
            contexts <= 1,
            "Unbound predecessors must be collected: {contexts}"
        );
        drop((client, host));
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
N.request{operation='storage',method='lexical_put',path='fixture.lua',offset=0,ordinal=1,bindings={value={value={kind='Literal',value=7},['local']=true}},return_id=false}
assert(N.request{operation='storage',method='lexical_get',path='fixture.lua',offset=0,ordinal=1}.value.value.value==7,'ordered reads must observe notification writes')
local scope=N.request{operation='storage',method='lexical_put',path='fixture.lua',offset=0,ordinal=1,bindings={},return_id=true}
assert(math.type(scope)=='integer','lexical publication must return its ID before dependent writes')
assert(pcall(N.request,{operation='storage',method='lexical_put',path='fixture.lua',offset=0,ordinal=0,bindings={},return_id=SYNCHRONOUS})==not SYNCHRONOUS,'only synchronous writes fail at the call')
assert(pcall(N.request,{operation='allocate'})==not SYNCHRONOUS)
local f=assert(io.open('callback-completed','w'));f:write('yes');f:close()
    "#.replace("SYNCHRONOUS", if synchronous { "true" } else { "false" })).unwrap();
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
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            let status = crate::worker::run_remote(&workspace, &mut command).unwrap();
            assert!(!status.success());
            assert!(root.join("callback-completed").is_file());
            let host = Host::start(workspace).unwrap();
            let mut client = Client::new(&host);
            client.command("begin");
            assert_eq!((client.call(json!({"operation":"allocate"})).value, client.call(json!({"operation":"storage","method":"lexical_get","path":"fixture.lua","offset":0,"ordinal":1})).value), (expected, Value::Null));
            client.command("commit");
            drop(client);
            drop(host);
            std::fs::remove_dir_all(root).unwrap();
        }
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
        assert_eq!(disk_context_copies(&root), 0);
        assert!(host.stats().unwrap()["read_snapshots"].as_u64().unwrap() > 0);
        client.command("begin");
        let rolled_back = client.call(json!({"operation":"allocate"})).value;
        drop(host);
        assert_eq!(disk_context_copies(&root), 0);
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
    fn snapshot_reads_do_not_wait_for_an_input_signal_publication() {
        let (root, host) = fixture();
        let publication = host.published.write().unwrap();
        let reader = host.clone();
        let (send, receive) = std::sync::mpsc::channel();
        let task = std::thread::spawn(move || {
            send.send(reader.read_model(0, json!({"kind":"module_inventory"})))
                .unwrap();
        });
        let answer = receive.recv_timeout(Duration::from_secs(1));
        drop(publication);
        task.join().unwrap();
        assert_eq!(answer.unwrap().unwrap()["freshness"]["state"], "preparing");
        drop(host);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn a_late_publication_cannot_erase_a_newer_buffer_signal() {
        let (root, host) = fixture();
        let path = root.join("model.lua");
        std::fs::write(&path, "local x=1\nreturn x\n").unwrap();
        let mut writer = Client::new(&host);
        writer.command("begin");
        let id = writer.call(json!({"operation":"allocate"})).value;
        assert!(writer.call(json!({"operation":"storage","method":"definition_put","id":id,"definition":{"kind":"Literal","value":1}})).ok);
        assert!(writer.call(json!({"operation":"storage","method":"lexical_put","path":path,"offset":10,"ordinal":1,"bindings":{"x":{"local":true,"value":{"kind":"Object","value":id}}}})).ok);
        writer.command("commit");
        let mut context = Client::new(&host);
        context.engine = host
            .bind_query(context.session, json!([]), false, false, 42)
            .recv()
            .unwrap()
            .unwrap();
        context.command("begin");
        let request = json!({"path":path,"offset":10,"expression":"x"});
        host.signal_buffers(
            42,
            json!([{"uri":crate::platform::file_uri(&path),"source":"local x=2\nreturn x\n"}]),
        )
        .unwrap();
        assert_eq!(
            host.read_model(42, request.clone()).unwrap()["freshness"]["state"],
            "preparing"
        );
        // A model-only pass may prune proofs without loading the edited file.
        assert!(
            context
                .call(json!({"operation":"storage","method":"check_dirty"}))
                .ok
        );
        let late = context.call(json!({"operation":"storage","method":"commit"}));
        assert!(!late.ok, "A stale context publication must be rejected");
        let result = host.read_model(42, request).unwrap();
        assert_eq!(result["freshness"]["state"], "preparing");
        assert!(result["object"].is_null());
        drop((context, writer, host));
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn a_closed_buffer_does_not_pin_a_later_disk_revision() {
        let (root, host) = fixture();
        let path = root.join("model.lua");
        let uri = crate::platform::file_uri(&path);
        std::fs::write(&path, "local x=1\nreturn x\n").unwrap();
        let mut writer = Client::new(&host);
        writer.command("begin");
        let id = writer.call(json!({"operation":"allocate"})).value;
        assert!(writer.call(json!({"operation":"storage","method":"definition_put","id":id,"definition":{"kind":"Literal","value":1}})).ok);
        assert!(writer.call(json!({"operation":"storage","method":"lexical_put","path":path,"offset":10,"ordinal":1,"bindings":{"x":{"local":true,"value":{"kind":"Object","value":id}}}})).ok);
        writer.command("commit");
        let buffers = json!([{"uri":uri,"source":"local x=2\nreturn x\n"}]);
        host.signal_buffers(42, buffers.clone()).unwrap();
        let mut context = Client::new(&host);
        context.engine = host
            .bind_query(context.session, buffers, false, false, 42)
            .recv()
            .unwrap()
            .unwrap();
        context.command("begin");
        host.signal_buffers(
            42,
            json!({"changed":true,"buffers":[{"uri":uri,"source":null}]}),
        )
        .unwrap();
        let late = context.call(json!({"operation":"storage","method":"commit"}));
        assert!(!late.ok, "A closed buffer must reject its old context");
        std::fs::write(&path, "local x=3\nreturn x\n").unwrap();
        context.engine = host
            .bind_query(context.session, json!([]), false, false, 42)
            .recv()
            .unwrap()
            .unwrap();
        context.command("begin");
        context.command("commit");
        assert!(host.published.read().unwrap().buffers[&42].is_empty());
        assert!(host.published.read().unwrap().versions[&42]
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .is_empty());
        drop((context, writer, host));
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn module_commits_hide_stale_bindings_until_the_builder_republishes_them() {
        let (root, host) = fixture();
        let path = root.join("model.lua");
        std::fs::write(&path, "local x=1\nreturn x\n").unwrap();
        let mut writer = Client::new(&host);
        writer.command("begin");
        let id = writer.call(json!({"operation":"allocate"})).value;
        assert!(writer.call(json!({"operation":"storage","method":"definition_put","id":id,"definition":{"kind":"Literal","value":1}})).ok);
        assert!(writer.call(json!({"operation":"storage","method":"lexical_put","path":path,"offset":10,"ordinal":1,"bindings":{"x":{"local":true,"value":{"kind":"Object","value":id}}}})).ok);
        writer.command("commit");
        let request = json!({"path":path,"offset":10,"expression":"x"});
        assert_eq!(
            host.read_model(0, request.clone()).unwrap()["object"]["value"],
            1
        );

        assert!(
            writer
                .call(json!({"operation":"transport","method":"publication","complete":false}))
                .ok
        );
        writer.command("begin");
        assert!(writer.call(json!({"operation":"storage","method":"definition_put","id":id,"definition":{"kind":"Literal","value":2}})).ok);
        writer.command("commit");
        let retained = host.read_model(0, request.clone()).unwrap();
        assert_eq!(retained["freshness"]["state"], "preparing");
        assert!(retained["object"].is_null());

        assert!(
            writer
                .call(json!({"operation":"transport","method":"publication","complete":true}))
                .ok
        );
        writer.command("begin");
        assert!(writer.call(json!({"operation":"storage","method":"lexical_put","path":path,"offset":10,"ordinal":1,"bindings":{"x":{"local":true,"value":{"kind":"Object","value":id}}}})).ok);
        writer.command("commit");
        let completed = host.read_model(0, request).unwrap();
        assert_eq!(completed["object"]["value"], 2);
        assert_eq!(completed["freshness"]["state"], "current");
        drop((writer, host));
        std::fs::remove_dir_all(root).unwrap();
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
    fn overlay_reuses_memory_layer_across_probe_metadata_and_incremental_edits() {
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
        assert_eq!(disk_context_copies(&root), 0);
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
    fn startup_cleans_legacy_snapshots_but_preserves_locked_legacy_files() {
        let (root, host) = fixture();
        let c = reader(&host, json!([]));
        let directory = root.join(".typeql/overlays");
        let dead = directory.join("dead.redb");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(&dead, b"abandoned").unwrap();
        std::fs::write(format!("{}.live", dead.display()), b"").unwrap();
        let live = directory.join("live.redb");
        std::fs::write(&live, b"reserved legacy data").unwrap();
        let guard = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(format!("{}.live", live.display()))
            .unwrap();
        guard.lock().unwrap();
        cleanup_overlays(&directory);
        assert!(!dead.exists());
        assert!(live.exists());
        assert_eq!(host.stats().unwrap()["snapshot_copies"], 0);
        assert_eq!(host.stats().unwrap()["snapshot_base_bytes"], 0);
        drop(guard);
        cleanup_overlays(&directory);
        assert!(!live.exists());
        drop((c, host));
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
