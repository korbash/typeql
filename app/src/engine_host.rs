//! Semantic state belongs to this thread, never to a disposable Lua process.
use crate::{saved::RequestFailure, workspace::Workspace};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{mpsc, Arc, Mutex, RwLock, RwLockReadGuard},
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
use state::run_actor;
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
    Script(u64, Answer<u64>),
    Batch(
        u64,
        Vec<IncomingCall>,
        tokio::sync::oneshot::Sender<Vec<Reply>>,
    ),
    Disconnect(u64),
    Quiesce(u64, Answer<()>),
    RebuildBegin(oneshot::Sender<Result<(), String>>),
    PlanModules(Vec<ModulePath>, Answer<(ModulePlan, ModuleStep), RequestFailure>),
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
    Stop,
}

pub(crate) enum ModuleCompletion {
    Executed,
    Removed(ModulePath),
    Deferred {
        module: ModulePath,
        call: typeql_core::lua_boundary::DeferredCall,
    },
    Unresolved {
        module: ModulePath,
        call: typeql_core::lua_boundary::DeferredCall,
    },
    Failed { module: ModulePath, message: String },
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
    lifetime: Option<Arc<Lifetime>>,
    remote: Option<crate::workspace_owner::Client>,
    /// Parses caused by this model, on the engine thread and its helpers.
    parse_work: typeql_protocol::lua::ParseWork,
    /// Set to interrupt the semantic work of the running rebuild in Rust.
    interrupt: Arc<std::sync::atomic::AtomicBool>,
}
struct Lifetime {
    sender: channel::UnboundedSender<Message>,
    thread: Mutex<Option<JoinHandle<()>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    journal: Arc<SavedFileJournal>,
}
impl Lifetime {
    fn shutdown(&self) {
        let mut thread = self.thread.lock().unwrap();
        if let Some(thread) = thread.take() {
            self.stop.store(true, std::sync::atomic::Ordering::Release);
            let _ = self.sender.send(Message::Stop);
            let _ = thread.join();
            // The engine has released its writer. Wait for in-flight journal
            // access, then close the handle shared with the filesystem watcher.
            self.journal.0.write().unwrap().take();
        }
    }
}
impl Drop for Lifetime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub(crate) struct SavedFileJournal(RwLock<Option<typeql_core::SavedFiles>>);

pub(crate) struct SavedFilesRead<'a>(RwLockReadGuard<'a, Option<typeql_core::SavedFiles>>);
impl std::ops::Deref for SavedFilesRead<'_> {
    type Target = typeql_core::SavedFiles;

    fn deref(&self) -> &Self::Target {
        self.0.as_ref().unwrap()
    }
}

impl SavedFileJournal {
    pub(crate) fn read(&self) -> Option<SavedFilesRead<'_>> {
        let files = self.0.read().unwrap();
        files.as_ref()?;
        Some(SavedFilesRead(files))
    }
}
impl Host {
    pub(crate) fn saved_file_journal(&self) -> Option<&Arc<SavedFileJournal>> {
        self.lifetime.as_ref().map(|lifetime| &lifetime.journal)
    }
    pub(crate) fn saved_files(&self) -> Option<SavedFilesRead<'_>> {
        self.saved_file_journal()?.read()
    }
    pub(crate) fn shutdown(&self) {
        if let Some(lifetime) = &self.lifetime {
            lifetime.shutdown();
        }
    }
    pub(crate) fn parse_work(&self) -> &typeql_protocol::lua::ParseWork {
        &self.parse_work
    }
    /// The flag that interrupts semantic evaluation on the engine thread.
    pub(crate) fn interrupt(&self) -> Arc<std::sync::atomic::AtomicBool> {
        self.interrupt.clone()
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
            lifetime: None,
            remote: Some(client),
            parse_work: Default::default(),
            interrupt: Default::default(),
        }
    }
    pub(crate) fn start_owned(workspace: Workspace) -> Result<Self, String> {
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
        let probe_work = typeql_core::interrupt::WorkCounters::current();
        let interrupt = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let engine_interrupt = interrupt.clone();
        let thread = std::thread::Builder::new()
            .name("typeql-engine".into())
            .stack_size(typeql_core::ENGINE_STACK_BYTES)
            .spawn(move || {
                let _parse_work = engine_parse_work.enter();
                let _probe_work = probe_work.as_ref().map(|work| work.enter());
                typeql_core::interrupt::install(engine_interrupt);
                let result = crate::saved::catch_request_panic("Semantic engine", || {
                    run_actor(
                        workspace,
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
            lifetime: Some(Arc::new(Lifetime {
                sender,
                thread: Mutex::new(Some(thread)),
                stop,
                journal: Arc::new(SavedFileJournal(RwLock::new(Some(saved_files)))),
            })),
            remote: None,
            parse_work,
            interrupt,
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
        candidates: Vec<ModulePath>,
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
            .send(Message::PlanModules(candidates, send))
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
    pub fn bind_script(&self, session: u64) -> Result<u64, String> {
        if let Some(remote) = &self.remote {
            return remote
                .call("script", json!({"session":session}))?
                .as_u64()
                .ok_or_else(|| "Invalid script context".into());
        }
        self.bind_script_context(session)
    }
    pub(crate) fn bind_script_context(&self, session: u64) -> Result<u64, String> {
        let (send, receive) = mpsc::channel();
        self.sender
            .send(Message::Script(session, send))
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
    typeql_core::interrupt::with_work_budget(|| {
        crate::saved::catch_request_panic("Semantic engine", request)
            .map_err(|failure| CoreError::Internal(failure.message))?
    })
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
