//! Semantic state belongs to this thread, never to a disposable Lua process.
use crate::{saved::RequestFailure, workspace::Workspace};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{mpsc, Arc, Mutex, RwLock},
    thread::JoinHandle,
    time::Instant,
};
use tokio::sync::{mpsc as channel, oneshot};
use typeql_core::{CoreError, ModulePath, ModulePlan, ModuleStep};
use typeql_protocol::engine::Reply;

mod state;
mod transport;
#[cfg(windows)]
mod windows_pipe;
use state::{run_actor, ScriptEnvironment};
use transport::IncomingCall;

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineBinding {
    pub engine: u64,
    pub reset: bool,
}

type Answer<T, E = String> = mpsc::Sender<Result<T, E>>;
type Published = Arc<RwLock<Option<PublishedRevision>>>;

#[derive(Clone)]
pub(crate) struct PublishedRevision {
    pub(crate) model: typeql_core::PublishedModel,
    pub(crate) sdk: Arc<crate::syntax::SdkIndex>,
}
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
    RebuildBegin(oneshot::Sender<Result<(), String>>),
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
    /// Parses caused by this model, on the engine thread and its helpers.
    parse_work: typeql_protocol::lua::ParseWork,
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
    pub(crate) fn parse_work(&self) -> &typeql_protocol::lua::ParseWork {
        &self.parse_work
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
            parse_work: Default::default(),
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
        let (sender, receiver) = channel::unbounded_channel();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopping = stop.clone();
        let send = sender.clone();
        let published: Published = Default::default();
        let read_models = published.clone();
        let (initialized, ready) = mpsc::channel();
        let parse_work = typeql_protocol::lua::ParseWork::default();
        let engine_parse_work = parse_work.clone();
        let thread = std::thread::Builder::new()
            .name("typeql-engine".into())
            .spawn(move || {
                let _parse_work = engine_parse_work.enter();
                let result = crate::saved::catch_request_panic("Semantic engine", || {
                    run_actor(
                        workspace,
                        model_inputs,
                        receiver,
                        send,
                        stopping,
                        read_models.clone(),
                        initialized,
                    );
                });
                // The receiver is still open here, so later actor calls cannot
                // observe a terminated engine with an accessible old publication.
                read_models
                    .write()
                    .unwrap_or_else(|error| error.into_inner())
                    .take();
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
            parse_work,
        })
    }
    pub(crate) fn published(&self) -> Result<typeql_core::PublishedModel, String> {
        self.published_revision().map(|revision| revision.model)
    }

    pub(crate) fn published_revision(&self) -> Result<PublishedRevision, String> {
        self.published
            .read()
            .map_err(|_| "Saved model is unavailable")?
            .clone()
            .ok_or_else(|| "Saved model is unavailable".into())
    }
    pub(crate) fn rebuild_begin_until(
        &self,
        check: impl Fn() -> Result<(), RequestFailure>,
    ) -> Result<(), RequestFailure> {
        use oneshot::error::TryRecvError;
        check()?;
        let (send, mut receive) = oneshot::channel();
        self.sender
            .send(Message::RebuildBegin(send))
            .map_err(|e| e.to_string())?;
        loop {
            if let Err(error) = check() {
                receive.close();
                // Once the actor acknowledges a start, the caller owns the
                // transaction and must finish it even if already cancelled.
                return match receive.try_recv() {
                    Ok(Ok(())) => Ok(()),
                    _ => Err(error),
                };
            }
            match receive.try_recv() {
                Ok(result) => return result.map_err(RequestFailure::from),
                Err(TryRecvError::Empty) => std::thread::sleep(std::time::Duration::from_millis(2)),
                Err(error) => return Err(error.to_string().into()),
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn rebuild_begin(&self) -> Result<(), String> {
        self.rebuild_begin_until(|| Ok(())).map_err(Into::into)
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
    pub fn disconnect(&self, session: u64) -> Result<(), String> {
        if let Some(remote) = &self.remote {
            return remote
                .call("disconnect", json!({"session":session}))
                .map(|_| ());
        }
        let (send, receive) = mpsc::channel();
        self.sender
            .send(Message::Quiesce(session, send))
            .map_err(|error| error.to_string())?;
        receive.recv().map_err(|error| error.to_string())?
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
        let parse_work = self.parse_work.clone();
        std::thread::spawn(move || {
            let _parse_work = parse_work.enter();
            let snapshot = crate::saved::catch_request_panic("Semantic inputs", || {
                crate::inputs::Snapshot::scan(
                    &workspace.root,
                    Some(&workspace.library),
                    &[],
                    None,
                    &[],
                )
            })
            .and_then(|result| result.map_err(RequestFailure::from));
            match snapshot {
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
}

fn guard<T>(request: impl FnOnce() -> Result<T, CoreError>) -> Result<T, CoreError> {
    crate::saved::catch_request_panic("Semantic engine", request)
        .map_err(|failure| CoreError::Internal(failure.message))?
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RebuildOutcome {
    pub(crate) storage: typeql_core::StorageStats,
    pub(crate) modules: Vec<String>,
    pub(crate) memo_hits: u64,
    pub(crate) committed: bool,
    pub(crate) error: Option<CoreError>,
}

#[cfg(all(test, unix))]
mod tests;
