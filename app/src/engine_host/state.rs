use super::transport::{connection, IncomingCall, IncomingRequest, TransportRequest};
#[cfg(windows)]
use super::windows_pipe::private_pipe;
use super::*;
use crate::syntax::SdkIndex;
use std::collections::{HashMap, VecDeque};
use typeql_core::lua_boundary::{CallMemo, LuaRequest, LuaResponse, StorageRequest};
use typeql_core::{Engine, EngineInputs, Transaction};
use typeql_protocol::engine::{Reply, VERSION};

pub(super) fn run_actor(
    workspace: Workspace,
    model_inputs: Option<Value>,
    mut receiver: channel::UnboundedReceiver<Message>,
    send: channel::UnboundedSender<Message>,
    stopping: Arc<std::sync::atomic::AtomicBool>,
    read_models: Published,
    initialized: Answer<typeql_core::SavedFiles>,
) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let tasks = tokio::task::LocalSet::new();
    tasks.block_on(&runtime, async {
        let (mut state, files) = match State::initialize(workspace, model_inputs, read_models) {
            Ok(initial) => initial,
            Err(error) => {
                let _ = initialized.send(Err(error.to_string()));
                return;
            }
        };
        if initialized.send(Ok(files)).is_err() {
            state.shutdown();
            return;
        }
        let mut tick = tokio::time::interval(std::time::Duration::from_millis(5));
        loop {
            let message = tokio::select! {
                biased;
                message = receiver.recv() => message,
                _ = tokio::task::yield_now(), if state.runnable() => None,
                _ = tick.tick() => None,
            };
            if stopping.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }
            match message {
                Some(Message::Connect(answer)) => {
                    let _ = answer.send(
                        guard(|| state.connect(send.clone())).map_err(|error| error.to_string()),
                    );
                }
                Some(Message::Bind(session, builder, answer)) => {
                    state.bindings.push_back((session, builder, answer))
                }
                Some(Message::Script(session, environment, answer)) => {
                    state.scripts.push_back((session, environment, answer));
                }
                Some(Message::Batch(session, calls, answer)) => state.pending.push_back(Batch {
                    session,
                    calls: calls.into(),
                    replies: Vec::new(),
                    answer,
                }),
                Some(Message::Disconnect(session)) => {
                    if let Err(error) = state.disconnect(session) {
                        eprintln!("typeql: {error}");
                    }
                }
                Some(Message::Quiesce(session, answer)) => {
                    let _ = answer.send(state.disconnect(session));
                }
                Some(Message::RebuildBegin(answer)) => {
                    if state.rebuilding {
                        let _ = answer.send(Err("rebuild already active".into()));
                    } else {
                        state.rebuilds.push_back(answer);
                    }
                }
                Some(Message::PlanModules(root, answer)) => {
                    let result = state.plan_modules(root);
                    let _ = answer.send(result.map_err(RequestFailure::from));
                }
                Some(Message::ModuleFinished(mut plan, completion, answer)) => {
                    let result = state.rebuild_step(|engine| {
                        let project = match completion {
                            ModuleCompletion::Executed => false,
                            ModuleCompletion::ProjectLoaded => true,
                            ModuleCompletion::Failed {
                                module,
                                message,
                                dependency,
                                project,
                            } => {
                                engine.record_module_failure(module, message, dependency)?;
                                project
                            }
                        };
                        let step = engine.advance_modules(&mut plan, project)?;
                        Ok((plan, step))
                    });
                    let _ = answer.send(result.map_err(RequestFailure::from));
                }
                Some(Message::RebuildFinish(success, pending, answer)) => {
                    let _ = answer.send(state.end_rebuild(success, pending));
                }
                Some(Message::Refresh(workspace, snapshot, answer)) => {
                    state.refreshes.push_back((workspace, snapshot, answer))
                }
                #[cfg(test)]
                Some(Message::CheckSpecReferences(session, references, answer)) => {
                    let result = guard(|| {
                        state
                            .sessions
                            .get(&session)
                            .and_then(|session| session.engine)
                            .and_then(|engine| state.engines.get(&engine))
                            .ok_or_else(|| CoreError::Internal("spec engine disconnected".into()))
                            .and_then(|engine| engine.engine.check_references(&references))
                    });
                    let _ = answer.send(result);
                }
                Some(Message::Stats(answer)) => {
                    let _ =
                        answer.send(guard(|| Ok(state.stats())).map_err(|error| error.to_string()));
                }
                Some(Message::EnvironmentNames(answer)) => {
                    let _ = answer.send(
                        guard(|| state.environment_names()).map_err(|error| error.to_string()),
                    );
                }
                Some(Message::Stop) => break,
                None => {}
            }
            state.drive();
        }
        state.shutdown();
    });
}

struct OwnedEngine {
    engine: Engine,
    owner: Option<u64>,
    retired: bool,
    executor_session: Option<u64>,
    /// Changes whenever Lua references into the context become invalid: the
    /// context is replaced or another executor uses it.
    context_generation: u64,
    script_previous_inputs: Option<Option<EngineInputs>>,
}

impl OwnedEngine {
    fn command(&mut self, transaction: Transaction) -> Result<(), CoreError> {
        self.with_engine(|engine| engine.command(transaction))
    }

    fn with_engine<T>(
        &mut self,
        run: impl FnOnce(&mut Engine) -> Result<T, CoreError>,
    ) -> Result<T, CoreError> {
        let (result, preserved) = self.engine.track_context(run);
        if !preserved {
            self.executor_session = None;
            self.context_generation += 1;
        }
        result
    }

    fn set_executor(&mut self, session: Option<u64>) {
        if self.executor_session != session {
            self.executor_session = session;
            self.context_generation += 1;
        }
    }

    fn restore_script_inputs(&mut self) {
        if let Some(inputs) = self.script_previous_inputs.take() {
            self.engine.replace_explicit_inputs(inputs);
        }
    }
}

/// The context generation a bound executor was told about and whether that
/// binding told it to discard its references.
struct Binding {
    generation: u64,
    reset: bool,
}

struct Session {
    engine: Option<u64>,
    binding: Option<Binding>,
    builder: bool,
    script: Option<ScriptEnvironment>,
    handshake: bool,
    aborted: bool,
    cancel: Arc<std::sync::atomic::AtomicBool>,
}
pub(super) enum ScriptEnvironment {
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
    rebuilds: VecDeque<oneshot::Sender<Result<(), String>>>,
    rebuilding: bool,
    rebuild_failure: Option<CoreError>,
    rebuild_modules: Vec<String>,
    name_scopes: Vec<(String, bool)>,
    rebuild_memo_hits: u64,
}
impl State {
    fn initialize(
        workspace: Workspace,
        model_inputs: Option<Value>,
        published: Published,
    ) -> Result<(Self, typeql_core::SavedFiles), CoreError> {
        let mut state = Self::new(workspace, model_inputs)?;
        let engine = &state.engines[&1].engine;
        let files = engine.saved_files()?;
        *published.write().unwrap() = Some(PublishedRevision {
            model: engine.published()?,
            sdk: SdkIndex::initial(&state.workspace.library),
        });
        state.published = published;
        Ok((state, files))
    }

    fn script(&mut self, session: u64, environment: ScriptEnvironment) -> Result<u64, CoreError> {
        if !self.sessions.contains_key(&session) {
            return Err("Client context closed".into());
        }
        if self.workspace.store_path() != std::path::Path::new(":memory:") {
            let inputs = self.script_inputs(session, 1, &environment);
            let engine = self.engines.get_mut(&1).unwrap();
            Self::start_saved_script(engine, session, inputs, self.snapshot.clone())?;
            let entry = self.sessions.get_mut(&session).unwrap();
            entry.binding = None;
            entry.engine = Some(1);
            entry.script = Some(environment);
            return Ok(1);
        }
        let mut engine = Engine::memory()?;
        let inputs = self.script_inputs(session, self.sequence + 1, &environment);
        engine.configure_snapshot(inputs, self.snapshot.clone())?;
        self.sequence += 1;
        let id = self.sequence;
        self.engines.insert(
            id,
            OwnedEngine {
                engine,
                owner: None,
                retired: true,
                executor_session: None,
                context_generation: 0,
                script_previous_inputs: None,
            },
        );
        let entry = self.sessions.get_mut(&session).unwrap();
        entry.engine = Some(id);
        entry.script = Some(environment);
        Ok(id)
    }
    fn start_saved_script(
        engine: &mut OwnedEngine,
        session: u64,
        inputs: EngineInputs,
        snapshot: crate::inputs::Snapshot,
    ) -> Result<(), CoreError> {
        engine.owner = Some(session);
        engine.set_executor(Some(session));
        engine.command(Transaction::Begin)?;
        engine.script_previous_inputs = Some(engine.engine.replace_explicit_inputs(None));
        engine.engine.configure_command(inputs, snapshot)
    }

    fn script_inputs(
        &self,
        session: u64,
        engine_id: u64,
        environment: &ScriptEnvironment,
    ) -> EngineInputs {
        let mut inputs = self.inputs();
        Self::client_environment(&mut inputs, environment);
        inputs
            .environment
            .insert("TYPEQL_ENGINE_SESSION".into(), session.to_string());
        inputs
            .environment
            .insert("TYPEQL_ENGINE_ID".into(), engine_id.to_string());
        inputs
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
        self.engines[&1].owner.is_none()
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
            rebuilds: VecDeque::new(),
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
                context_generation: 0,
                script_previous_inputs: None,
            },
        );
        Ok(state)
    }
    fn connect(
        &mut self,
        sender: channel::UnboundedSender<Message>,
    ) -> Result<Endpoint, CoreError> {
        self.sequence += 1;
        let session = self.sequence;
        #[cfg(unix)]
        let endpoint = {
            let (server, stream) =
                std::os::unix::net::UnixStream::pair().map_err(|e| e.to_string())?;
            server.set_nonblocking(true).map_err(|e| e.to_string())?;
            let server = tokio::net::UnixStream::from_std(server).map_err(|e| e.to_string())?;
            tokio::task::spawn_local(connection(server, session, sender));
            Endpoint { session, stream }
        };
        #[cfg(windows)]
        let endpoint = {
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
            Endpoint { session, pipe }
        };
        self.sessions.insert(
            session,
            Session {
                engine: None,
                binding: None,
                builder: false,
                script: None,
                handshake: false,
                aborted: false,
                cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            },
        );
        Ok(endpoint)
    }
    fn disconnect(&mut self, session: u64) -> Result<(), String> {
        if let Some(entry) = self.sessions.remove(&session) {
            entry
                .cancel
                .store(true, std::sync::atomic::Ordering::Release);
        }
        let result = guard(|| self.release_command(session));
        if result.is_err() {
            self.recover_session(session);
        }
        self.pending.retain(|batch| batch.session != session);
        self.bindings.retain(|binding| binding.0 != session);
        self.scripts.retain(|script| script.0 != session);
        self.collect();
        result.map_err(|error| error.to_string())
    }

    fn release_command(&mut self, session: u64) -> Result<(), CoreError> {
        for (id, engine) in &mut self.engines {
            if engine.owner == Some(session) {
                if self.rebuilding && *id == 1 {
                    self.rebuild_failure.get_or_insert_with(|| {
                        CoreError::Internal("Lua builder disconnected during saved rebuild".into())
                    });
                } else {
                    engine.command(Transaction::Abort)?;
                    engine.restore_script_inputs();
                }
                engine.owner = None;
                self.aborts += 1;
            }
        }
        Ok(())
    }

    fn recover_session(&mut self, session: u64) {
        if let Some(entry) = self.sessions.get_mut(&session) {
            entry.aborted = true;
        }
        for engine in self
            .engines
            .values_mut()
            .filter(|engine| engine.owner == Some(session))
        {
            Self::recover_engine(engine);
            self.aborts += 1;
        }
    }

    fn recover_engine(engine: &mut OwnedEngine) {
        engine.restore_script_inputs();
        engine.owner = None;
        engine.set_executor(None);
        engine.context_generation += 1;
        if let Err(error) = guard(|| engine.with_engine(Engine::recover_command)) {
            eprintln!("typeql: cannot recover interrupted engine command: {error}");
        }
    }
    fn collect(&mut self) {
        self.engines.retain(|id, e| {
            *id == 1
                || !e.retired
                || e.owner.is_some()
                || self.sessions.values().any(|s| s.engine == Some(*id))
        });
    }
    fn bind_engine(&mut self, session: u64, builder: bool) -> Result<EngineBinding, CoreError> {
        let entry = self
            .sessions
            .get_mut(&session)
            .ok_or("engine session disconnected")?;
        let saved = self.engines.get_mut(&1).unwrap();
        let reset = saved.executor_session != Some(session);
        saved.set_executor(Some(session));
        entry.binding = Some(Binding {
            generation: saved.context_generation,
            reset,
        });
        entry.engine = Some(1);
        entry.builder = builder;
        entry.script = None;
        Ok(EngineBinding { engine: 1, reset })
    }

    /// A begun command makes its session the executor whose references the
    /// context now carries.
    fn claim_context(engine: &mut OwnedEngine, entry: &mut Session, session: u64) {
        engine.set_executor(Some(session));
        if let Some(binding) = &mut entry.binding {
            binding.generation = engine.context_generation;
        }
    }

    fn start_rebuild(&mut self) -> Result<(), String> {
        let result = guard(|| self.rebuild_begin());
        if result.is_err() {
            self.reset_rebuild();
            Self::recover_engine(self.engines.get_mut(&1).unwrap());
        }
        result.map_err(|error| error.to_string())
    }

    fn rebuild_begin(&mut self) -> Result<(), CoreError> {
        if self.rebuilding {
            return Err("rebuild already active".into());
        }
        self.engines
            .get_mut(&1)
            .unwrap()
            .command(Transaction::Begin)?;
        #[cfg(all(test, unix))]
        tests::inject(&self.workspace.root, tests::PanicPoint::RebuildBegin);
        self.engines[&1].engine.saved_rebuild(true);
        self.rebuilding = true;
        Ok(())
    }

    fn plan_modules(&mut self, root: ModulePath) -> Result<(ModulePlan, ModuleStep), CoreError> {
        #[cfg(all(test, unix))]
        let path = self.workspace.root.clone();
        self.rebuild_step(|engine| {
            #[cfg(all(test, unix))]
            tests::inject(&path, tests::PanicPoint::Plan);
            let mut plan = engine.plan_modules(Some(root))?;
            let step = engine.advance_modules(&mut plan, false)?;
            Ok((plan, step))
        })
    }

    fn rebuild_step<T>(
        &mut self,
        step: impl FnOnce(&Engine) -> Result<T, CoreError>,
    ) -> Result<T, CoreError> {
        if !self.rebuilding {
            return Err("no saved rebuild active".into());
        }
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

    fn reset_rebuild(&mut self) {
        self.rebuilding = false;
        self.name_scopes.clear();
        self.rebuild_failure = None;
        self.rebuild_modules.clear();
        self.rebuild_memo_hits = 0;
        let saved = self.engines.get_mut(&1).unwrap();
        saved.owner = None;
        saved.engine.saved_rebuild(false);
    }

    fn end_rebuild(
        &mut self,
        success: bool,
        pending: BTreeMap<String, Option<String>>,
    ) -> Result<RebuildOutcome, String> {
        if !self.rebuilding {
            return Err("no saved rebuild active".into());
        }
        let mut sdk = None;
        let result = guard(|| self.rebuild_finish(success, pending, &mut sdk));
        self.reset_rebuild();
        if result.is_err() {
            Self::recover_engine(self.engines.get_mut(&1).unwrap());
            if let Some(sdk) = sdk {
                if let Err(error) = guard(|| self.recover_publication(sdk)) {
                    self.published.write().unwrap().take();
                    eprintln!("typeql: cannot recover durable publication: {error}");
                }
            }
        }
        result.map_err(|error| error.to_string())
    }

    fn recover_publication(&self, sdk: Arc<SdkIndex>) -> Result<(), CoreError> {
        let model = self.engines[&1].engine.published()?;
        let revision = model.revision()?;
        let mut published = self.published.write().unwrap();
        let previous = published
            .as_ref()
            .map(|revision| revision.model.revision())
            .transpose()?;
        if previous != Some(revision) {
            *published = Some(PublishedRevision { model, sdk });
        }
        Ok(())
    }

    fn rebuild_finish(
        &mut self,
        success: bool,
        pending: BTreeMap<String, Option<String>>,
        sdk_candidate: &mut Option<Arc<SdkIndex>>,
    ) -> Result<RebuildOutcome, CoreError> {
        let saved = self.engines.get_mut(&1).unwrap();
        let finish_error = self.rebuild_failure.take().or_else(|| {
            success
                .then(|| {
                    saved.engine.saved_names_finish()?;
                    saved.engine.complete_saved(&pending).map(|_| ())
                })
                .and_then(Result::err)
        });
        saved.engine.saved_names_end();
        let committed = success && finish_error.is_none();
        let command = if committed {
            Transaction::Commit
        } else {
            Transaction::Abort
        };
        #[cfg(all(test, unix))]
        tests::inject(&self.workspace.root, tests::PanicPoint::Finish(command));
        let storage = if committed {
            let previous = self
                .published
                .read()
                .unwrap()
                .as_ref()
                .map(|rev| rev.sdk.clone());
            let sdk =
                SdkIndex::updated(&self.workspace.library, &self.snapshot, previous.as_ref())?;
            *sdk_candidate = Some(sdk.clone());
            let (publication, storage) = saved.engine.commit_saved()?;
            #[cfg(all(test, unix))]
            tests::inject(&self.workspace.root, tests::PanicPoint::AfterDurableCommit);
            *self.published.write().unwrap() = Some(PublishedRevision {
                model: publication,
                sdk,
            });
            storage
        } else {
            let attempted = saved.engine.storage_stats()?;
            saved.command(command)?;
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
                .configure_command(inputs, snapshot)?;
            self.name_scopes = vec![(self.workspace.entrypoint.clone(), true)];
        } else {
            self.engines
                .get_mut(&1)
                .unwrap()
                .with_engine(|engine| engine.configure_snapshot(inputs, snapshot))?;
        }
        Ok(())
    }
    fn can_dispatch(&self, session: u64, call: &IncomingCall) -> bool {
        if self.rebuilding
            && call.engine == 1
            && self
                .sessions
                .get(&session)
                .is_some_and(|entry| entry.script.is_some())
            && matches!(
                &call.request,
                Ok(IncomingRequest::Lua(LuaRequest::Storage(
                    StorageRequest::Begin { .. }
                )))
            )
        {
            return false;
        }
        self.engines
            .get(&call.engine)
            .and_then(|engine| engine.owner)
            .is_none_or(|owner| owner == session)
    }

    fn runnable(&self) -> bool {
        self.saved_available() && (!self.refreshes.is_empty() || !self.bindings.is_empty())
            || self.script_available() && (!self.scripts.is_empty() || !self.rebuilds.is_empty())
            || self.pending.iter().any(|batch| {
                batch.answer.is_closed()
                    || batch
                        .calls
                        .front()
                        .is_some_and(|call| self.can_dispatch(batch.session, call))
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
                        } else {
                            Self::recover_engine(self.engines.get_mut(&1).unwrap());
                        }
                        Err(error)
                    });
                    let _ = answer.send(result.map_err(RequestFailure::from));
                    progress = true;
                }
            }
            if self.script_available() {
                if let Some(answer) = self.rebuilds.pop_front() {
                    if !answer.is_closed() {
                        let result = self.start_rebuild();
                        if answer.send(result).is_err() && self.rebuilding {
                            let _ = self.end_rebuild(false, BTreeMap::new());
                        }
                    }
                    if self.rebuilding {
                        for answer in self.rebuilds.drain(..) {
                            let _ = answer.send(Err("rebuild already active".into()));
                        }
                    }
                    progress = true;
                } else if let Some((session, environment, answer)) = self.scripts.pop_front() {
                    let result = guard(|| self.script(session, environment));
                    if result.is_err() {
                        self.recover_session(session);
                    }
                    let _ = answer.send(result.map_err(|error| error.to_string()));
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
                let result = guard(|| self.bind_engine(session, builder));
                let _ = answer.send(result.map_err(|error| error.to_string()));
                progress = true;
            }
            for _ in 0..self.pending.len() {
                if budget == 0 || started.elapsed() >= std::time::Duration::from_millis(3) {
                    break;
                }
                let mut batch = self.pending.pop_front().unwrap();
                if batch.answer.is_closed() {
                    if let Err(error) = self.disconnect(batch.session) {
                        eprintln!("typeql: {error}");
                    }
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
                    if !self.can_dispatch(batch.session, call) {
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
                } else {
                    self.recover_session(session);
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
            .get(&session)
            .ok_or("engine session disconnected")?;
        if let Ok(IncomingRequest::Transport(TransportRequest::Handshake {
            version,
            engine_hash,
        })) = &incoming
        {
            if *version != VERSION || engine_hash != typeql_core::ENGINE_HASH {
                return Err("incompatible engine transport version".into());
            }
            self.sessions.get_mut(&session).unwrap().handshake = true;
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
        let begin = transaction.is_some_and(|(command, _)| command == Transaction::Begin);
        let resumed_script =
            if begin && engine_id == 1 && !self.rebuilding && self.saved_available() {
                entry
                    .script
                    .as_ref()
                    .map(|environment| self.script_inputs(session, 1, environment))
            } else {
                None
            };
        let entry = self.sessions.get_mut(&session).unwrap();
        if begin {
            entry.aborted = false;
        }
        let engine = self.engines.get_mut(&engine_id).ok_or("unknown engine")?;
        if let Some((command, script)) = transaction {
            if script.is_some() && entry.script.is_none() {
                return Err("script execution context requires a script session".into());
            }
            // A binding that kept its references is valid only for the context
            // it was bound to; another session or a refresh may have replaced it.
            let bound = engine_id == 1 && command == Transaction::Begin && entry.script.is_none();
            if bound
                && entry.binding.as_ref().is_some_and(|binding| {
                    !binding.reset && binding.generation != engine.context_generation
                })
            {
                return Err("engine context changed after binding; bind the engine again".into());
            }
            if engine_id == 1 && self.rebuilding {
                if command != Transaction::Begin && engine.owner != Some(session) {
                    return Err("command belongs to another session".into());
                }
                if !entry.builder {
                    return Err("saved rebuild requires the builder session".into());
                }
                match command {
                    Transaction::Begin => {
                        engine.owner = Some(session);
                        Self::claim_context(engine, entry, session);
                    }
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
            // The initial bind already started the first disk script command.
            if command == Transaction::Begin
                && entry.script.is_some()
                && engine.owner == Some(session)
            {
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
            let starting = command == Transaction::Begin && engine.owner.is_none();
            if starting {
                engine.owner = Some(session);
            }
            let finish_transient_command = command == Transaction::Commit && engine_id == 1;
            let result = if let Some(inputs) = resumed_script {
                Self::start_saved_script(engine, session, inputs, self.snapshot.clone())
            } else if finish_transient_command {
                engine.with_engine(Engine::finish_script)
            } else {
                engine.command(command)
            }
            .and_then(|()| {
                if let Some(path) = script {
                    engine.engine.script_module_begin(path)?;
                }
                Ok(())
            });
            if command == Transaction::Begin {
                if starting && result.is_err() {
                    let _ = engine.command(Transaction::Abort);
                    engine.restore_script_inputs();
                    engine.owner = None;
                    engine.set_executor(None);
                    entry.aborted = true;
                } else if bound && result.is_ok() {
                    Self::claim_context(engine, entry, session);
                }
            } else {
                if result.is_err() && !finish_transient_command {
                    let _ = engine.command(Transaction::Abort);
                }
                engine.restore_script_inputs();
                engine.owner = None;
                entry.aborted = command == Transaction::Abort || result.is_err();
                engine.engine.saved_names_end();
                if command == Transaction::Commit && result.is_ok() {
                    self.commits += 1;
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
            TransportRequest::ModuleExecuting { name, path } => {
                if let Some(path) = &path {
                    self.engines[&1].engine.module_executing(&name, path);
                }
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
        let script_reserved = self.engines[&1]
            .owner
            .and_then(|session| self.sessions.get(&session))
            .is_some_and(|session| session.script.is_some());
        json!({"calls":self.calls,"commits":self.commits,"aborts":self.aborts,"sessions":self.sessions.len(),"engines":self.engines.len(),"methods":self.methods,"saved_script_reserved":script_reserved})
    }

    fn environment_names(&self) -> Result<BTreeSet<String>, CoreError> {
        let mut names = BTreeSet::new();
        for engine in self.engines.values() {
            if let Ok(found) = engine.engine.environment_names() {
                names.extend(found);
            }
        }
        Ok(names)
    }
    fn shutdown(&mut self) {
        self.published.write().unwrap().take();
        let sessions: Vec<_> = self.sessions.keys().copied().collect();
        for session in sessions {
            if let Err(error) = self.disconnect(session) {
                eprintln!("typeql: {error}");
            }
        }
        self.engines.clear();
    }
}
fn wire_value(value: impl serde::Serialize) -> Result<Value, CoreError> {
    serde_json::to_value(value).map_err(|error| CoreError::Internal(error.to_string()))
}

#[cfg(all(test, unix))]
#[path = "state_tests.rs"]
mod state_tests;
