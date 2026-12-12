//! TypeQL semantics. All inputs and outputs are data; this crate never executes
//! user formulas or asks Lua to resolve a type or render SQL.
pub use allocations::Allocator;
pub use diagnostics::EngineDiagnostics;
pub use error::{AmbiguityContext, CoreError, ReadFailure};
pub use storage::{CellDiagnostic, ModulePath, ModulePlan, ModuleStep, SavedFiles, StorageStats};
/// Pure address normalization shared by the Lua file-context bridge and readers.
/// This addresses a Name; it does not create a namespace or import its exports.
pub fn file_namespace_name(path: &str, root: &str, suffix: Option<&str>) -> String {
    let path = storage::canonical_project_path(path, Some(root));
    let base = format!("file:{}", path.strip_suffix(".lua").unwrap_or(&path));
    match suffix {
        Some(suffix) => typeql_protocol::lua::named_file_namespace(&base, suffix),
        None => base,
    }
}
/// File namespace addresses are produced only by `tq.file_namespace`; an
/// ordinary namespace name cannot spell one.
pub fn file_namespace_address(name: &str) -> bool {
    name.starts_with("file:") || name.starts_with("file-named:")
}
mod dimension_display;
pub mod read_model;
pub use read_model::PublishedModel;
pub const SEMANTICS_VERSION: u32 = storage::SEMANTICS_VERSION;
/// Stack for threads that evaluate, store or compile plans. Plans nest up to
/// `semantic_plan::depth::MAX_FORMULA_DEPTH`, and those walks recurse.
pub const ENGINE_STACK_BYTES: usize = 256 << 20;
pub const ENGINE_HASH: &str = concat!(env!("TYPEQL_SEMANTIC_HASH"), ":", env!("CARGO_PKG_VERSION"));
pub use formula::{Expression, ExpressionKind, Operator};
pub use operations::builtin_method_construction;
pub mod datum;
pub mod interrupt;
/// Longest input chain of a formula; Lua stops a module that builds a deeper one.
pub use semantic_plan::depth::MAX_FORMULA_DEPTH;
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
}
mod allocations;
mod context;
mod diagnostics;
mod error;
mod explorer;
mod formula;
mod metric_properties;
mod module_graph;
mod semantic_plan;
mod storage_kind;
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
    pub fn module_get(
        &self,
        name: &str,
        path: &str,
    ) -> Result<lua_boundary::ModuleInfo, CoreError> {
        self.0.store.module_get(name, path)
    }
    pub fn save_module_return(
        &self,
        result: lua_boundary::ModuleSave,
    ) -> Result<lua_boundary::ModuleOutput, CoreError> {
        self.with(|| {
            let graph = self.0.module_graph.borrow();
            self.0
                .store
                .save_module_return(result, |input| graph.returned_reference(input))
        })
    }
    pub fn module_callable(
        &self,
        key: &lua_boundary::CallableKey,
    ) -> Result<Option<lua_boundary::CallableCode>, CoreError> {
        self.0.store.module_callable(key)
    }
    pub fn name_facts(
        &self,
        batch: lua_boundary::DeclarationBatch,
        notification: bool,
    ) -> Result<(), CoreError> {
        self.0.check_module_failure()?;
        let result: Result<(), CoreError> = self.with(|| {
            let mut graph = self.0.module_graph.borrow_mut();
            if !batch.builtins.is_empty() {
                graph.register_builtins(batch.builtins)?;
            }
            for fact in batch.records {
                let location = fact.location();
                if let Err(error) = graph.name_fact(fact) {
                    let error = Self::declaration_failure(error, location);
                    if error.fails_module() {
                        self.0.module_failed(error.clone());
                    }
                    return Err(error);
                }
            }
            Ok(())
        });
        if let Some(error) = result.as_ref().err().filter(|error| !error.fails_module()) {
            self.0.fail(error.clone());
            if notification {
                self.notification_failed(error.clone());
            }
        }
        result
    }
    /// An exhausted engine budget is a model diagnostic at the declaration
    /// where the work stopped: the module fails there and its declarations are
    /// replaced (semantics §3.3). A cancellation and every other failure of
    /// the engine still stop the command.
    fn declaration_failure(
        error: CoreError,
        location: Option<lua_boundary::DeclarationLocation>,
    ) -> CoreError {
        if !interrupt::exhausted(&error) {
            return error;
        }
        let message = match location {
            Some(location) => format!("{}:{}: {error}", location.path, location.line),
            None => error.to_string(),
        };
        CoreError::Semantic(error::SemanticError::new(
            error::SemanticErrorKind::WorkBudget,
            message,
        ))
    }
    /// The pending located failure of the executing module, if any.
    pub(crate) fn pending_module_failure(&self) -> Result<(), CoreError> {
        self.0.check_module_failure()
    }
    pub fn notification_failed(&self, error: CoreError) {
        self.0.notification_failed(error);
    }
    pub fn namespace_names(
        &self,
        namespace: &str,
        views: Vec<lua_boundary::ViewOptions>,
    ) -> Result<Vec<String>, CoreError> {
        self.with(|| {
            let graph = self.0.module_graph.borrow();
            graph.namespace_names(namespace, views)
        })
    }
    pub fn namespace_callables(&self) -> Result<Vec<lua_boundary::NamespaceCallable>, CoreError> {
        self.0.store.namespace_callables()
    }

    pub fn read_namespace_callable(
        &self,
        namespace: String,
        name: String,
    ) -> Result<Option<lua_boundary::NamespaceCallable>, CoreError> {
        self.attempt("storage:read_namespace_callable", || {
            let selected = self.0.store.read_namespace_callable(namespace.clone(), name.clone())?;
            self.0.store.observe_namespace_call(
                &namespace, &name, selected.as_ref().map(|value| value.key.clone()),
            )?;
            Ok(selected)
        })
    }

    pub fn observe_namespace_call(&self, namespace: &str, name: &str, key: Option<lua_boundary::CallableKey>) -> Result<(), CoreError> {
        self.0.store.observe_namespace_call(namespace, name, key)
    }
    pub fn defer_module(&self, module: ModulePath, call: lua_boundary::DeferredCall) -> Result<(), CoreError> {
        self.0.module_finished();
        self.0.store.defer_module(module, call)
    }
    pub fn delete_module(&self, module: &ModulePath) -> Result<(), CoreError> {
        self.0.store.delete_module(&module.name)
    }
    pub fn plan_modules(&self, candidates: Vec<ModulePath>) -> Result<ModulePlan, CoreError> {
        self.with(|| ModulePlan::new(&self.0.store, candidates))
    }
    pub fn advance_modules(&self, plan: &mut ModulePlan) -> Result<ModuleStep, CoreError> {
        self.with(|| {
            // The scheduler needs the current export bindings, while
            // symbolic readers retain their Name inputs until the wave ends.
            module_graph::stage_saved_bindings()?;
            let step = plan.next(&self.0.store)?;
            if matches!(step, ModuleStep::Complete) {
                module_graph::advance_saved_wave()?;
            }
            Ok(step)
        })
        .map_err(|error: CoreError| match &plan.active {
            Some(module) => error.at_work_budget_location(|| module.path.clone()),
            None => error,
        })
    }
    pub fn record_module_failure(
        &self,
        module: ModulePath,
        message: String,
        dependency: Option<String>,
    ) -> Result<(), CoreError> {
        self.0.module_finished();
        self.module_failure(
            Some(&module.name),
            &module.path,
            &message,
            dependency.as_deref(),
        )
    }
    pub fn record_unresolved_call(
        &self,
        module: ModulePath,
        call: lua_boundary::DeferredCall,
    ) -> Result<(), CoreError> {
        self.0.module_finished();
        self.attempt("module_graph:unresolved_call", || {
            module_graph::unresolved_call(&self.0, module, call)
        })
    }

    pub fn start_exported_call(
        &self,
        request: lua_boundary::CallStart,
    ) -> Result<lua_boundary::CallMemo, CoreError> {
        self.with(|| {
            let graph = self.0.module_graph.borrow();
            self.0
                .store
                .start_exported_call(request, |input| graph.returned_reference(input))
        })
    }
    pub fn cancel_exported_call(&self, key: &str) -> Result<(), CoreError> {
        self.0.store.cancel_exported_call(key)
    }
    pub fn finish_exported_call(&self, request: lua_boundary::CallFinish) -> Result<(), CoreError> {
        self.with(|| {
            let graph = self.0.module_graph.borrow();
            self.0
                .store
                .finish_exported_call(request, |input| graph.returned_reference(input))
        })
    }
    pub fn complete_saved(
        &self,
        pending: &std::collections::BTreeMap<String, Option<String>>,
    ) -> Result<u64, CoreError> {
        self.0.store.complete_saved(pending)
    }

    /// Capture the final write counters while the rebuild is still reversible.
    pub fn commit_saved(&self) -> Result<(PublishedModel, StorageStats), CoreError> {
        let mut stats = self.with(|| self.0.commit(|| self.0.store.stats()))?;
        self.0.store.commit_stats(&mut stats);
        Ok((self.published()?, stats))
    }

    pub fn published(&self) -> Result<PublishedModel, CoreError> {
        self.0.store.published()
    }
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self, CoreError> {
        let store = if path.as_ref() == std::path::Path::new(":memory:") {
            storage::Store::memory()?
        } else {
            storage::Store::shared(path.as_ref())?
        };
        Ok(Self(std::rc::Rc::new(context::CoreContext::new(store))))
    }
    pub fn configure_command(
        &mut self,
        inputs: EngineInputs,
        snapshot: typeql_protocol::inputs::Snapshot,
    ) -> Result<(), CoreError> {
        let root = inputs.root.to_string_lossy().into_owned();
        let hash = inputs.engine_hash.clone();
        *self.0.store.explicit_inputs.borrow_mut() = Some(inputs);
        self.0.store.configure_snapshot(&root, &hash, snapshot)
    }
    /// Replace the host's input overrides without observing or writing any files.
    pub fn replace_explicit_inputs(&self, inputs: Option<EngineInputs>) -> Option<EngineInputs> {
        self.0.store.explicit_inputs.replace(inputs)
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
        let result = self.with(|| self.0.command(command));
        if command == Transaction::Abort {
            self.0 = std::rc::Rc::new(context::CoreContext::new(self.0.store.clone()));
        }
        result
    }
    /// Discard a command whose Rust execution unwound. Start from the durable
    /// database with fresh semantic state and no command-local references.
    pub fn recover_command(&mut self) -> Result<(), CoreError> {
        self.0 = std::rc::Rc::new(context::CoreContext::new(self.0.store.recover()?));
        self.0.store.begin()
    }

    /// A script may use the workspace's saved inputs, but its definitions and
    /// input observations are local to the script.
    pub fn finish_script(&mut self) -> Result<(), CoreError> {
        let result = self.with(|| {
            self.0.prepare_commit()?;
            self.0.store.validate_command_inputs()
        });
        self.command(Transaction::Abort)?;
        result
    }

    pub fn reset_session(&mut self) {
        self.0 = std::rc::Rc::new(context::CoreContext::new(self.0.store.clone()));
    }

    /// Run a host operation and report whether its Lua references remain valid.
    pub fn track_context<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> (T, bool) {
        let previous = self.0.clone();
        let result = run(self);
        (result, std::rc::Rc::ptr_eq(&self.0, &previous))
    }
    /// End a failed Lua unit's name staging without aborting the outer writer.
    pub fn abort_unit_names(&self) {
        self.0.store.abort_unit_names();
    }
    pub fn saved_names_begin(&self, module: &str) -> Result<(), CoreError> {
        self.0.store.saved_names_begin(module)
    }
    /// Record the file of a module the builder starts executing.
    pub fn module_executing(&self, module: &str, path: &str) {
        self.0.module_finished();
        self.0.store.module_executing(module, path)
    }
    pub fn saved_name_scope(
        &self,
        module: &str,
        factory: bool,
        replace: bool,
    ) -> Result<(), CoreError> {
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
            self.0.store.saved_name_scope_finish(module, factory)?;
            module_graph::stage_saved_bindings()
        })
        .map_err(|error| {
            error.at_work_budget_location(|| format!("module {module}"))
        })
    }
    pub fn saved_name_failure(&self, module: &str, factory: bool) -> Result<(), CoreError> {
        self.0.store.saved_execution_failure(module, factory)
    }
    pub fn saved_names_end(&self) {
        self.0.store.saved_names_end();
    }
    pub fn saved_names_finish(&self) -> Result<(), CoreError> {
        self.0.store.saved_names_end();
        self.finish_names()
    }
    pub fn memory() -> Result<Self, crate::CoreError> {
        Ok(Self(std::rc::Rc::new(context::CoreContext::new(
            storage::Store::memory()?,
        ))))
    }
    pub fn storage_stats(&self) -> Result<StorageStats, CoreError> {
        self.attempt("storage:stats", || Ok(self.0.store.stats()))
    }

    pub fn engine_diagnostics(
        &self,
        enabled: Option<bool>,
    ) -> Result<EngineDiagnostics, CoreError> {
        self.attempt("diagnostics:", || {
            if let Some(enabled) = enabled {
                self.0.stats.enabled.set(enabled);
            }
            Ok(self.0.stats.snapshot(self.0.store.stats()))
        })
    }

    pub fn semantic_revision(&self) -> u64 {
        self.0.store.semantic_revision()
    }

    pub fn observe_file(&self, path: &str, loaded_source: Option<&str>) -> Result<(), CoreError> {
        self.attempt("storage:file", || {
            self.0.store.observe_loaded_file(path, loaded_source)
        })
    }

    pub fn runtime_source(&self, path: String, source: String) -> Result<(), CoreError> {
        self.attempt("storage:runtime_source", || {
            interrupt::count_work(interrupt::WorkKind::FactorySourceTransfers);
            self.0.store.runtime_source(path, source);
            Ok(())
        })
    }

    pub fn input_versions(&self) -> Result<BTreeMap<String, Option<String>>, CoreError> {
        self.attempt("storage:input_versions", || self.0.store.input_versions())
    }

    pub fn finish_names(&self) -> Result<(), CoreError> {
        self.attempt("module_graph:names_finish", || {
            module_graph::finish_names(&self.0)
        })
    }

    pub(crate) fn module_failure(
        &self,
        module: Option<&str>,
        path: &str,
        message: &str,
        dependency: Option<&str>,
    ) -> Result<(), CoreError> {
        self.attempt("module_graph:module_failure", || {
            module_graph::module_failure(&self.0, module, path, message, dependency)
        })
    }

    pub fn check_references(&self, references: &[String]) -> Result<(), CoreError> {
        self.attempt("module_graph:check", || {
            module_graph::check_references(references)
        })
    }

    #[cfg(test)]
    pub(crate) fn declaration_diagnostics(
        &self,
        path: Option<&str>,
    ) -> Result<Vec<CellDiagnostic>, CoreError> {
        self.attempt("module_graph:diagnostics", || {
            self.0.store.cell_errors(path)
        })
    }

    #[cfg(test)]
    pub(crate) fn validate_declarations(&self) -> Result<(), CoreError> {
        self.attempt("module_graph:validate", || {
            let diagnostics = self.0.store.cell_errors(None)?;
            if diagnostics.is_empty() {
                return Ok(());
            }
            Err(diagnostics
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
                .into())
        })
    }

    fn attempt<T>(
        &self,
        label: &'static str,
        run: impl FnOnce() -> Result<T, CoreError>,
    ) -> Result<T, CoreError> {
        let _allocations = allocations::Meter::new(&self.0.stats);
        let started = std::time::Instant::now();
        if self.0.stats.enabled.get() {
            *self
                .0
                .stats
                .requests
                .borrow_mut()
                .entry(label.into())
                .or_default() += 1;
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.with(run)))
            .unwrap_or_else(|failure| Err(CoreError::from_panic(failure)));
        if self.0.stats.enabled.get() {
            diagnostics::add(
                &self.0.stats.dispatch_ns,
                started.elapsed().as_nanos() as u64,
            );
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

mod dimensions;
use typeql_protocol::inputs;
mod invertibility;
mod membership;
pub mod metrics;
mod model;
mod operations;
mod recoverability;
mod scope;
mod semantics;
pub mod sets;
pub mod sql;
mod storage;
pub mod temporal;
