//! TypeQL semantics. All inputs and outputs are data; this crate never executes
//! user formulas or asks Lua to resolve a type or render SQL.
pub use allocations::Allocator;
pub use error::CoreError;
pub use storage::{SavedFiles, SourceLocation};
/// Pure address normalization shared by the Lua file-context bridge and readers.
/// This addresses a Name; it does not create a namespace or import its exports.
pub fn file_namespace_name(path: &str, root: &str) -> String {
    let path = storage::canonical_project_path(path, Some(root));
    format!("file:{}", path.strip_suffix(".lua").unwrap_or(&path))
}
mod read_model;
mod dimension_display;
pub use read_model::PublishedModel;
pub const SEMANTICS_VERSION: u32 = storage::SEMANTICS_VERSION;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectId(pub u64);
pub const ENGINE_HASH: &str = concat!(env!("TYPEQL_SEMANTIC_HASH"), ":", env!("CARGO_PKG_VERSION"));
pub use formula::{Expression, Operator};
pub mod lua_boundary;
use serde_json::Value;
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
mod arena;
mod arena_transform;
mod catalog;
mod context;
mod diagnostics;
mod error;
mod explorer;
mod formula;
mod ir;
mod lookup;
mod lowering;
mod metric_create;
mod metric_operation;
mod module_graph;
mod project_stores;
mod rows;
mod semantic_plan;
mod type_presentation;

/// An explicitly owned semantic session for Rust embedders. Handles belong to
/// this engine and its store; independent engines never share hidden state.
pub struct Engine(std::rc::Rc<context::CoreContext>);
impl Engine {
    pub fn saved_files(&self) -> Result<SavedFiles, CoreError> {
        self.0.store.saved_files()
    }
    pub fn type_node(&self, mut request: lua_boundary::TypeNodeRequest) -> Result<String, CoreError> {
        if let Some(source) = request.declaration.source() {
            *source = self.0.store.module_namespace(source);
        }
        self.with(|| context::with_sets(|sets| semantic_plan::identity::construct(sets, request.declaration)))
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
    pub fn compile_dimension(&self, request: lua_boundary::CompileDimension) -> Result<Value, CoreError> {
        project_stores::compile_dimension(&self.0, request)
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
    pub fn reference_view(&self, input: lua_boundary::CellInput) -> Result<u64, CoreError> {
        let target = self.0.project_stores.active();
        project_stores::with_graph(&self.0, target, |graph| graph.reference_view(input))
    }
    pub fn cell_identity(&self, input: lua_boundary::DimensionInput) -> Result<lua_boundary::CellId, CoreError> {
        let target = project_stores::query_target(&self.0, Some(&input))?;
        project_stores::with_graph(&self.0, target, |graph| graph.projected_identity(input))
    }
    pub fn namespace_exports(&self, request: lua_boundary::NamespaceExports) -> Result<Vec<lua_boundary::PublishedExport>, CoreError> {
        project_stores::namespace_exports(&self.0, request)
    }
    pub fn namespace_names(&self, namespace: &str, views: Vec<lua_boundary::ViewOptions>) -> Result<Vec<String>, CoreError> {
        self.with(|| {
            let graph = self.0.module_graph.borrow();
            graph.namespace_names(namespace, views)
        })
    }
    pub(crate) fn namespace_member_view(&self, namespace: &str, name: &str) -> Result<Option<u64>, CoreError> {
        self.with(|| {
            let graph = self.0.module_graph.borrow();
            graph.namespace_member(namespace, name)
        })
    }
    pub fn namespace_object(&self, namespace: &str, name: &str) -> Result<lua_boundary::NamespaceObject, CoreError> {
        self.with(|| {
            let graph = self.0.module_graph.borrow();
            graph.namespace_object(namespace, name)
        })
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
    pub fn declaration_location(&self, id: ObjectId) -> Result<Option<SourceLocation>, CoreError> {
        self.0.store.declaration_location(id.0)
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

    /// Session coordinators serialize these boundaries with request().
    pub fn command(&mut self, method: &str) -> Result<(), CoreError> {
        if method == "begin" {
            self.0.store.reset_request();
        }
        let result = self.with(|| self.0.command(method));
        if method == "abort" {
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
        self.request(serde_json::json!({"operation":"module_graph","method":"names_finish"}))
            .map(|_| ())
    }
    pub fn reset_runtime(&mut self) {
        self.0.project_stores.reset();
        self.0.catalog.borrow_mut().sources.reset_runtime();
    }
    /// Discard transient source addresses when the Lua executor changes.
    pub fn reset_query_runtime(&mut self) {
        self.0.project_stores.reset_runtime_aliases();
        self.0.catalog.borrow_mut().sources.reset_runtime();
    }
    pub fn checkpoint(&self, path: &std::path::Path) -> Result<(), CoreError> {
        self.0.store.checkpoint(path)
    }
    pub fn semantic_epoch(&self) -> u64 {
        self.0.catalog.borrow().sources.semantic_epoch + self.0.project_stores.semantic_epoch()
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
    pub fn request(&self, request: Value) -> Result<Value, CoreError> {
        let _allocations = allocations::Meter::new(&self.0.stats);
        let started = std::time::Instant::now();
        if self.0.stats.enabled.get() {
            let key = format!(
                "{}:{}",
                request["operation"].as_str().unwrap_or(""),
                request["method"].as_str().unwrap_or("")
            );
            *self.0.stats.requests.borrow_mut().entry(key).or_default() += 1;
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.with(|| dispatch(request))
        }))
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
    /// A notification has no immediate caller to receive an error. Retain it
    /// until the command boundary so a failed write cannot be acknowledged as
    /// a successful saved model.
    pub fn notification(&self, request: Value) -> Result<Value, CoreError> {
        let result = self.request(request);
        if let Err(error) = &result {
            self.0.notification_failed(error.clone());
        }
        result
    }
    pub fn with<T>(&self, f: impl FnOnce() -> T) -> T {
        context::enter(std::rc::Rc::clone(&self.0), f)
    }
}

pub mod conformance;
pub mod dependencies;
mod dimensions;
pub mod expressions;
pub mod finite;
use typeql_protocol::inputs;
mod inspection;
mod membership;
pub mod metrics;
mod model;
mod operations;
mod presentation;
mod scope;
mod semantics;
mod set_ops;
mod set_requests;
pub mod sets;
mod sources;
pub mod sql;
mod storage;
pub mod temporal;

pub fn dispatch(request: Value) -> Result<Value, crate::CoreError> {
    if !context::is_entered() {
        return Err("TypeQL requires an explicit Engine context".into());
    }
    project_stores::dispatch(request)
}
fn execute_operation(mut request: Value) -> Result<Value, crate::CoreError> {
    let result = if request["graph"]["arena"] == true {
        if request["operation"] == "expressions" && request["method"] == "pullback" {
            let mut handles = vec![request["parent"].clone()];
            if let Some(projection) = request["projection"].as_object() {
                handles.extend(projection.values().cloned());
            }
            request["graph"]["expression_handles"] = serde_json::json!(handles);
        }
        request["graph"] = arena::capture(&request["graph"])?;
        arena::finish(dispatch_data(&request)?)?
    } else {
        dispatch_data(&request)?
    };
    context::with(|c| {
        let mut sets = c.sets.borrow_mut();
        sets.promote_value(&request)?;
        sets.promote_value(&result)
    })?;
    Ok(result)
}
fn dispatch_data(request: &Value) -> Result<Value, crate::CoreError> {
    match request["operation"].as_str().unwrap_or("") {
        "storage" => context::with(|c| match request["method"].as_str().unwrap_or("") {
            method @ ("begin" | "commit" | "abort") => {
                c.command(method)?;
                Ok(serde_json::json!(true))
            }
            "flush" => {
                c.flush()?;
                Ok(serde_json::json!(true))
            }
            _ => c.store.evaluate(request),
        }),
        "diagnostics" => diagnostics::evaluate(request),
        "allocate" => Ok(serde_json::json!(allocate()?)),
        "compile" => match request["method"].as_str() {
            Some("quote") => Ok(Value::String(sql::quote(
                request["value"]
                    .as_str()
                    .ok_or("SQL identifier must be a string")?,
            ))),
            Some("qualified") => Ok(Value::String(sql::qualified(
                request["value"]
                    .as_str()
                    .ok_or("SQL identifier must be a string")?,
            ))),
            _ => sql::compile(request["graph"].clone()),
        },
        "sets" => set_requests::evaluate(request),
        "temporal" => temporal::evaluate(request),
        "expressions" => expressions::evaluate(request),
        "conformance" => conformance::evaluate(request),
        "finite" => finite::evaluate(request),
        "metrics" => metrics::evaluate(request),
        "operations" => operations::evaluate(request),
        "arena" => arena::evaluate(request),
        "catalog" => catalog::evaluate(request),
        "metric_create" => metric_create::evaluate(request),
        "grouping" => rows::grouping(request),
        "group_projection" => rows::project_group(request),
        "row_members" => rows::members(request),
        "ir" => ir::evaluate(request),
        "dependencies" => dependencies::evaluate(request),
        "explorer" => explorer::evaluate(request),
        operation => Err(format!("unknown TypeQL core operation {operation}").into()),
    }
}

pub(crate) fn allocate() -> Result<u64, crate::CoreError> {
    context::with(|context| context.store.allocate())
}
