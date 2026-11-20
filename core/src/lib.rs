//! TypeQL semantics. All inputs and outputs are data; this crate never executes
//! user formulas or asks Lua to resolve a type or render SQL.
pub use allocations::Allocator;
pub use error::CoreError;
pub use diagnostics::EngineDiagnostics;
pub use storage::{CellDiagnostic, SavedFiles, StorageStats};
/// Pure address normalization shared by the Lua file-context bridge and readers.
/// This addresses a Name; it does not create a namespace or import its exports.
pub fn file_namespace_name(path: &str, root: &str) -> String {
    let path = storage::canonical_project_path(path, Some(root));
    format!("file:{}", path.strip_suffix(".lua").unwrap_or(&path))
}
pub mod read_model;
mod dimension_display;
pub use read_model::PublishedModel;
pub const SEMANTICS_VERSION: u32 = storage::SEMANTICS_VERSION;
pub const ENGINE_HASH: &str = concat!(env!("TYPEQL_SEMANTIC_HASH"), ":", env!("CARGO_PKG_VERSION"));
pub use formula::{Expression, Operator};
pub mod lua_boundary;
use std::collections::BTreeMap;
/// Inputs owned by an embedding process. No process-global environment changes
/// are needed by the workspace owner.
#[derive(Clone, Default)]
pub struct EngineInputs {
    pub root: std::path::PathBuf,
    pub library: Option<std::path::PathBuf>,
    pub artifacts: Vec<std::path::PathBuf>,
    pub engine_hash: String,
    /// Complete environment of the evaluating client; missing names are unset.
    pub environment: std::collections::HashMap<String, String>,
    /// Digests of client inputs; secret values never cross the owner protocol.
    pub environment_hashes: std::collections::HashMap<String, Option<String>>,
}
mod allocations;
mod context;
mod diagnostics;
mod error;
mod explorer;
mod formula;
mod metric_properties;
mod module_graph;
mod project_stores;
mod semantic_plan;
mod type_presentation;

/// Lifecycle of one semantic write transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transaction {
    Begin,
    Commit,
    Abort,
}

/// An explicitly owned semantic session for Rust embedders. Handles belong to
/// this engine and its store; independent engines never share hidden state.
pub struct Engine(std::rc::Rc<context::CoreContext>);
impl Engine {
    pub fn saved_files(&self) -> Result<SavedFiles, CoreError> {
        self.0.store.saved_files()
    }
    pub fn module_get(&self, name: &str, path: &str) -> Result<lua_boundary::ModuleInfo, CoreError> {
        self.0.store.module_get(name, path)
    }
    pub fn save_module_return(&self, result: lua_boundary::ModuleSave) -> Result<lua_boundary::ModuleOutput, CoreError> {
        self.with(|| {
            self.0.flush()?;
            let graph = self.0.module_graph.borrow();
            self.0.store.save_module_return(result, |input| graph.returned_reference(input), |input| graph.physical_binding_key(input))
        })
    }
    pub fn module_callable(&self, key: &lua_boundary::CallableKey) -> Result<Option<lua_boundary::CallableCode>, CoreError> {
        self.0.store.module_callable(key)
    }
    pub fn name_facts(&self, batch: lua_boundary::DeclarationBatch, notification: bool) -> Result<(), CoreError> {
        let result = project_stores::name_facts(&self.0, batch);
        if let Err(error) = &result {
            self.0.fail(error.clone());
            if notification { self.notification_failed(error.clone()); }
        }
        result
    }
    pub fn notification_failed(&self, error: CoreError) {
        self.0.notification_failed(error);
    }
    pub fn namespace_names(&self, namespace: &str, views: Vec<lua_boundary::ViewOptions>) -> Result<Vec<String>, CoreError> {
        self.with(|| {
            let graph = self.0.module_graph.borrow();
            graph.namespace_names(namespace, views)
        })
    }
    pub fn namespace_callable(&self, namespace: &str, name: &str) -> Result<Option<lua_boundary::CallableKey>, CoreError> {
        self.0.store.namespace_callable(namespace, name)
    }
    pub fn module_work(&self, request: lua_boundary::ModuleWorkRequest) -> Result<Vec<lua_boundary::ModuleWork>, CoreError> {
        self.with(|| {
            module_graph::advance_saved_wave(request.finalize)?;
            self.0.store.module_work(request)
        })
    }
    pub fn start_exported_call(&self, request: lua_boundary::CallStart) -> Result<lua_boundary::CallMemo, CoreError> {
        self.with(|| {
            self.0.flush()?;
            let graph = self.0.module_graph.borrow();
            self.0.store.start_exported_call(request, |input| graph.returned_reference(input))
        })
    }
    pub fn cancel_exported_call(&self, key: &str) -> Result<(), CoreError> {
        self.0.store.cancel_exported_call(key)
    }
    pub fn finish_exported_call(&self, request: lua_boundary::CallFinish) -> Result<(), CoreError> {
        self.with(|| {
            self.0.flush()?;
            let graph = self.0.module_graph.borrow();
            self.0.store.finish_exported_call(request, |input| graph.returned_reference(input))
        })
    }
    pub fn complete_saved(
        &self,
        pending: &std::collections::BTreeMap<String, Option<String>>,
    ) -> Result<u64, CoreError> {
        self.0.store.complete_saved(pending)
    }

    pub fn published(&self) -> Result<PublishedModel, CoreError> {
        let mut model = self.0.store.published()?;
        model.explorer = self.0.explorer.borrow().snapshot();
        Ok(model)
    }
    pub fn environment_names(&self) -> Result<Vec<String>, CoreError> {
        self.0.store.environment_names()
    }
    pub fn input_environment_hash(&self, name: &str) -> Option<String> {
        self.0.store.environment_hash(name)
    }
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self, CoreError> {
        let store = if path.as_ref() == std::path::Path::new(":memory:") {
            storage::Store::memory()?
        } else {
            storage::Store::shared(path.as_ref())?
        };
        Ok(Self(std::rc::Rc::new(context::CoreContext::new(store))))
    }
    pub fn configure_rebuild(
        &mut self,
        inputs: EngineInputs,
        snapshot: typeql_protocol::inputs::Snapshot,
    ) -> Result<(), CoreError> {
        let root = inputs.root.to_string_lossy().into_owned();
        let hash = inputs.engine_hash.clone();
        *self.0.store.explicit_inputs.borrow_mut() = Some(inputs);
        self.0.store.configure_snapshot(&root, &hash, snapshot)
    }
    pub fn saved_rebuild(&self, active: bool) {
        self.0.store.saved_rebuild.set(active);
    }
    pub fn configure(&mut self, inputs: EngineInputs) -> Result<(), CoreError> {
        self.configure_inputs(inputs, None)
    }
    /// Share a validated startup inventory with other engines in this host.
    /// File identity/stamp checks still reject stale digests in the scanner.
    pub fn configure_snapshot(
        &mut self,
        inputs: EngineInputs,
        snapshot: typeql_protocol::inputs::Snapshot,
    ) -> Result<(), CoreError> {
        self.configure_inputs(inputs, Some(snapshot))
    }
    fn configure_inputs(
        &mut self,
        inputs: EngineInputs,
        snapshot: Option<typeql_protocol::inputs::Snapshot>,
    ) -> Result<(), CoreError> {
        let root = inputs.root.to_string_lossy().into_owned();
        let hash = inputs.engine_hash.clone();
        let before = self.0.store.cache_epoch.get();
        self.0.store.reset_request();
        *self.0.store.explicit_inputs.borrow_mut() = Some(inputs);
        let result = (|| {
            self.0.store.start_command()?;
            if let Some(snapshot) = snapshot {
                self.0.store.configure_snapshot(&root, &hash, snapshot)?;
            } else {
                self.0.store.configure(&root, &hash)?;
            }
            self.0.store.commit()?;
            self.0.store.finish_command()
        })();
        if result.is_err() {
            let _ = self.0.store.abort();
            let _ = self.0.store.finish_command();
            self.reset_session();
        } else if self.0.store.cache_epoch.get() != before {
            self.reset_session();
        }
        result
    }

    /// Session coordinators serialize these boundaries with semantic operations.
    pub fn command(&mut self, command: Transaction) -> Result<(), CoreError> {
        if command == Transaction::Begin {
            self.0.store.reset_request();
        }
        let result = self.with(|| self.0.command(command));
        if command == Transaction::Abort {
            self.0 = std::rc::Rc::new(context::CoreContext::new(self.0.store.clone()));
        }
        result
    }
    pub fn reset_session(&mut self) {
        self.0 = std::rc::Rc::new(context::CoreContext::new(self.0.store.clone()));
    }
    /// End a failed Lua unit's name staging without aborting the outer writer.
    pub fn abort_unit_names(&self) {
        self.0.store.abort_unit_names();
    }
    pub fn saved_names_begin(&self, module: &str) -> Result<(), CoreError> {
        self.0.store.saved_names_begin(module)
    }
    pub fn saved_name_scope(&self, module: &str, factory: bool, replace: bool) -> Result<(), CoreError> {
        self.0.store.saved_name_scope(module, factory, replace)
    }
    /// Register an explicit script through the ordinary module API, then enter
    /// its execution scope without replacing the saved workspace model.
    pub fn script_module_begin(&self, path: &str) -> Result<(), CoreError> {
        let module = self.0.store.module_namespace(path);
        self.module_get(&module, path)?;
        self.saved_name_scope(&module, false, false)
    }
    pub fn saved_name_scope_finish(&self, module: &str, factory: bool) -> Result<(), CoreError> {
        self.with(|| {
            let mut graph = self.0.module_graph.borrow_mut();
            self.0.store.saved_name_scope_finish(module, factory)?;
            graph.saved_cell_wave().map(|_| ())
        })
    }
    pub fn saved_name_failure(&self, module: &str, factory: bool) -> Result<(), CoreError> {
        self.0.store.saved_name_failure(module, factory)
    }
    pub fn saved_names_end(&self) {
        self.0.store.saved_names_end();
    }
    pub fn saved_names_finish(&self) -> Result<(), CoreError> {
        self.0.store.saved_names_end();
        self.finish_names()
    }
    pub fn reset_runtime(&mut self) {
        self.0.project_stores.reset();
    }
    /// Discard transient source addresses when the Lua executor changes.
    pub fn reset_query_runtime(&mut self) {
        self.0.project_stores.reset_active();
    }
    pub fn checkpoint(&self, path: &std::path::Path) -> Result<(), CoreError> {
        self.0.store.checkpoint(path)
    }
    pub fn project_store(&self) -> u16 {
        self.0.project_stores.active()
    }
    pub fn database_opens(&self) -> u64 {
        self.0.store.database_opens.get()
    }
    pub fn memory() -> Result<Self, crate::CoreError> {
        Ok(Self(std::rc::Rc::new(context::CoreContext::new(
            storage::Store::memory()?,
        ))))
    }
    pub fn flush(&self) -> Result<(), CoreError> {
        self.in_active_store("storage:flush", context::CoreContext::flush)
    }

    pub fn storage_stats(&self) -> Result<StorageStats, CoreError> {
        self.in_active_store("storage:stats", |c| Ok(c.store.stats()))
    }

    pub fn engine_diagnostics(&self, enabled: Option<bool>) -> Result<EngineDiagnostics, CoreError> {
        self.in_active_store("diagnostics:", |c| {
            if let Some(enabled) = enabled {
                c.stats.enabled.set(enabled);
            }
            Ok(c.stats.snapshot(c.store.stats()))
        })
    }

    pub fn allocate_id(&self) -> Result<u64, CoreError> {
        self.attempt("allocate:", || self.0.store.allocate())
    }

    pub fn semantic_revision(&self) -> u64 {
        self.0.store.semantic_revision()
    }

    pub fn observe_file(&self, path: &str, loaded_source: Option<&str>) -> Result<(), CoreError> {
        self.attempt("storage:file", || self.0.store.observe_loaded_file(path, loaded_source))
    }

    pub fn observe_code_file(&self, path: &str, mode: lua_boundary::CodeFileMode) -> Result<(), CoreError> {
        use lua_boundary::CodeFileMode;
        match mode {
            CodeFileMode::Bytes => self.attempt("storage:file_bytes", || self.0.store.observe_code_file(path, mode)),
            CodeFileMode::Source => self.in_active_store("storage:lua_code_file", |c| c.store.observe_code_file(path, mode)),
        }
    }

    pub fn observe_environment(&self, name: &str, observation: lua_boundary::EnvironmentObservation) -> Result<(), CoreError> {
        self.attempt("storage:environment", || self.0.store.observe_environment(name, observation))
    }

    pub fn observe_require(&self, name: &str) -> Result<(), CoreError> {
        self.attempt("storage:module_require", || self.0.store.observe_required_module(name, false))
    }

    pub fn runtime_source(&self, path: String, source: String) -> Result<(), CoreError> {
        self.attempt("storage:runtime_source", || {
            self.0.store.runtime_source(path, source);
            Ok(())
        })
    }

    pub fn syntax_state(&self, path: &str) -> Result<Option<lua_boundary::SyntaxState>, CoreError> {
        self.attempt("storage:syntax_state", || self.0.store.syntax_state(path))
    }

    pub fn input_versions(&self) -> Result<BTreeMap<String, Option<String>>, CoreError> {
        self.in_active_store("storage:input_versions", |c| c.store.input_versions())
    }

    pub fn begin_names(&self) -> Result<(), CoreError> {
        self.attempt("module_graph:names_begin", || {
            self.0.store.cell_names_begin();
            Ok(())
        })
    }

    pub fn finish_names(&self) -> Result<(), CoreError> {
        self.attempt("module_graph:names_finish", || module_graph::finish_names(&self.0))
    }

    pub fn module_failure(&self, failure: lua_boundary::ModuleFailure) -> Result<(), CoreError> {
        self.in_active_store("module_graph:module_failure", |c| module_graph::module_failure(c, failure))
    }

    pub fn check_references(&self, references: &[String]) -> Result<(), CoreError> {
        self.attempt("module_graph:check", || {
            module_graph::check_references(references)?;
            self.0.project_stores.for_each(|child| {
                context::enter(child.clone(), || module_graph::check_references(references))
            })
        })
    }

    pub fn declaration_diagnostics(&self, path: Option<&str>, all: bool) -> Result<Vec<CellDiagnostic>, CoreError> {
        if all {
            self.attempt("module_graph:diagnostics", || self.all_diagnostics(path))
        } else {
            self.in_active_store("module_graph:diagnostics", |c| c.store.cell_errors(path))
        }
    }

    pub fn validate_declarations(&self) -> Result<(), CoreError> {
        self.attempt("module_graph:validate", || {
            let diagnostics = self.all_diagnostics(None)?;
            if diagnostics.is_empty() {
                return Ok(());
            }
            Err(diagnostics.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n").into())
        })
    }

    fn all_diagnostics(&self, path: Option<&str>) -> Result<Vec<CellDiagnostic>, CoreError> {
        self.0.flush()?;
        let mut diagnostics = self.0.store.cell_errors(path)?;
        self.0.project_stores.for_each(|child| {
            diagnostics.extend(child.store.cell_errors(path)?);
            Ok(())
        })?;
        Ok(diagnostics)
    }

    fn in_active_store<T>(&self, label: &'static str, run: impl FnOnce(&context::CoreContext) -> Result<T, CoreError>) -> Result<T, CoreError> {
        self.attempt(label, || {
            let active = self.0.project_stores.active();
            let store = self.0.project_stores.context(&self.0, active)?;
            context::enter(store.clone(), || run(&store))
        })
    }

    fn attempt<T>(&self, label: &'static str, run: impl FnOnce() -> Result<T, CoreError>) -> Result<T, CoreError> {
        let _allocations = allocations::Meter::new(&self.0.stats);
        let started = std::time::Instant::now();
        if self.0.stats.enabled.get() {
            *self.0.stats.requests.borrow_mut().entry(label.into()).or_default() += 1;
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.with(run)))
            .unwrap_or_else(|failure| Err(CoreError::from_panic(failure)));
        if self.0.stats.enabled.get() {
            diagnostics::add(&self.0.stats.dispatch_ns, started.elapsed().as_nanos() as u64);
        }
        if let Err(error) = &result {
            self.0.fail(error.clone());
        }
        result
    }

    pub fn with<T>(&self, f: impl FnOnce() -> T) -> T {
        context::enter(std::rc::Rc::clone(&self.0), f)
    }
}

pub mod conformance;
mod dimensions;
use typeql_protocol::inputs;
mod membership;
pub mod metrics;
mod model;
mod operations;
mod scope;
mod semantics;
pub mod sets;
pub mod sql;
mod storage;
pub mod temporal;

