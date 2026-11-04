//! TypeQL semantics. All inputs and outputs are data; this crate never executes
//! user formulas or asks Lua to resolve a type or render SQL.
pub use allocations::Allocator;
pub use error::CoreError;
pub use storage::overlay::Snapshot as EngineSnapshot;
pub use storage::SourceLocation;
mod read_model;
pub use read_model::PublishedModel;
pub const SEMANTICS_VERSION: u32 = storage::SEMANTICS_VERSION;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectId(pub u64);
pub const ENGINE_HASH: &str = concat!(env!("TYPEQL_SEMANTIC_HASH"), ":", env!("CARGO_PKG_VERSION"));
pub use formula::{Expression, Operator};
use serde_json::Value;
/// Inputs owned by an embedding process. No process-global environment changes
/// are needed when saved and overlay engines coexist on the host thread.
#[derive(Clone, Default)]
pub struct EngineInputs {
    pub root: std::path::PathBuf,
    pub library: Option<std::path::PathBuf>,
    pub artifacts: Vec<std::path::PathBuf>,
    pub engine_hash: String,
    /// Failure rows belong to the saved model or one retained client context.
    pub failure_context: String,
    pub overlays: std::collections::HashMap<String, Option<String>>,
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
mod inference;
mod ir;
mod lookup;
mod lowering;
mod metric_create;
mod metric_operation;
mod module_graph;
mod project_stores;
mod rows;
mod type_presentation;

/// An explicitly owned semantic session for Rust embedders. Handles belong to
/// this engine and its store; independent engines never share hidden state.
pub struct Engine(std::rc::Rc<context::CoreContext>);
impl Engine {
    pub fn snapshot(&self) -> Result<std::sync::Arc<EngineSnapshot>, CoreError> {
        self.0.store.snapshot()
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
    pub fn lexical_object(
        &self,
        path: &str,
        offset: u64,
        name: &str,
    ) -> Result<Option<ObjectId>, CoreError> {
        self.0
            .store
            .lexical_object(path, offset, name)
            .map(|binding| match binding {
                storage::LexicalObject::Uncaptured
                | storage::LexicalObject::Stale
                | storage::LexicalObject::SdkModule => None,
                storage::LexicalObject::Value(id) => id.map(ObjectId),
            })
    }
    pub fn overlay(
        base: std::sync::Arc<EngineSnapshot>,
        path: &std::path::Path,
    ) -> Result<Self, CoreError> {
        let store = storage::Store::overlay(base, path)?;
        Ok(Self(std::rc::Rc::new(context::CoreContext::new(store))))
    }
    /// Contexts initially share the immutable delta. A later edit detaches only
    /// changed table pages, so independently owned commands cannot overwrite one another.
    pub fn fork_context(&self) -> Result<Self, CoreError> {
        let context = context::CoreContext::new(self.0.store.fork_context()?);
        if let Some(snapshot) = self.0.explorer.borrow().snapshot() {
            *context.explorer.borrow_mut() = explorer::State::from_snapshot(snapshot);
        }
        Ok(Self(std::rc::Rc::new(context)))
    }
    pub fn overlay_bytes(&self) -> u64 {
        self.0.store.overlay_bytes()
    }
    pub fn overlay_records(&self) -> u64 {
        self.0.store.overlay_records()
    }
    /// Hard limit for the complete context delta; exceeding it aborts without eviction.

    pub fn set_context_memory_limit(&self, bytes: u64) {
        self.0.store.context_memory_limit(bytes);
    }
    pub fn reset_context_base(&mut self) -> Result<bool, CoreError> {
        let Some(store) = self.0.store.fresh_context_base()? else {
            return Ok(false);
        };
        self.0 = std::rc::Rc::new(context::CoreContext::new(store));
        Ok(true)
    }
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self, CoreError> {
        let store = if path.as_ref() == std::path::Path::new(":memory:") {
            storage::Store::memory()?
        } else {
            storage::Store::shared(path.as_ref())?
        };
        Ok(Self(std::rc::Rc::new(context::CoreContext::new(store))))
    }
    pub fn validate_context_inputs(
        &self,
        latest: &std::collections::HashMap<String, Option<String>>,
    ) -> Result<(), CoreError> {
        self.0.store.validate_context_inputs(latest)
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
        let same_inputs = self
            .0
            .store
            .explicit_inputs
            .borrow()
            .as_ref()
            .is_some_and(|old| {
                let environment = |values: &std::collections::HashMap<String, String>| {
                    values
                        .iter()
                        .filter(|(name, _)| {
                            !matches!(
                                name.as_str(),
                                "TYPEQL_ENGINE_SESSION"
                                    | "TYPEQL_ENGINE_ID"
                                    | "TYPEQL_EXPLORER_URL"
                                    | "TYPEQL_EXPLORER_TOKEN"
                            )
                        })
                        .map(|(name, value)| (name.clone(), value.clone()))
                        .collect::<std::collections::BTreeMap<_, _>>()
                };
                old.overlays == inputs.overlays
                    && old.environment_hashes == inputs.environment_hashes
                    && environment(&old.environment) == environment(&inputs.environment)
            });
        let previous_revision = self.0.store.model_revision();
        let previous_graph = (same_inputs && self.0.store.is_context())
            .then(|| self.0.explorer.borrow().snapshot())
            .flatten();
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
            // Dropping request scratch must not change the generation of an
            // unchanged model. The next graph ensure still checks its signature.
            if let Some(graph) =
                previous_graph.filter(|_| previous_revision == self.0.store.model_revision())
            {
                *self.0.explorer.borrow_mut() = explorer::State::from_snapshot(graph);
            }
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
    pub fn reset_runtime(&mut self) {
        self.0.project_stores.reset();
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
pub mod namespaces;
mod operations;
mod presentation;
pub mod reverse;
mod scope;
mod semantics;
mod set_ops;
mod set_requests;
pub mod sets;
mod sources;
pub mod sql;
mod storage;
pub mod temporal;
pub mod types;

pub fn dispatch(request: Value) -> Result<Value, crate::CoreError> {
    if !context::is_entered() {
        return Err("TypeQL requires an explicit Engine context".into());
    }
    project_stores::dispatch(request)
}
fn execute_operation(mut request: Value) -> Result<Value, crate::CoreError> {
    if !context::is_entered() {
        return Err("TypeQL requires an explicit Engine context".into());
    }
    if request["graph"]["arena"] == true {
        if request["operation"] == "expressions" && request["method"] == "pullback" {
            let mut handles = vec![request["parent"].clone()];
            if let Some(projection) = request["projection"].as_object() {
                handles.extend(projection.values().cloned());
            }
            request["graph"]["expression_handles"] = serde_json::json!(handles);
        }
        request["graph"] = arena::capture(&request["graph"])?;
        let result = arena::finish(dispatch_data(&request)?)?;
        context::with(|c| {
            let mut sets = c.sets.borrow_mut();
            sets.promote_value(&request)?;
            sets.promote_value(&result)
        })?;
        return Ok(result);
    }
    let result = dispatch_data(&request)?;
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
            "module_put" | "application_put" | "registry_put" => {
                c.flush()?;
                c.store.evaluate(request)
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
        "types" => types::evaluate(request),
        "temporal" => temporal::evaluate(request),
        "expressions" => expressions::evaluate(request),
        "reverse" => reverse::evaluate(request),
        "conformance" => conformance::evaluate(request),
        "finite" => finite::evaluate(request),
        "metrics" => metrics::evaluate(request),
        "operations" => operations::evaluate(request),
        "arena" => arena::evaluate(request),
        "catalog" => catalog::evaluate(request),
        "metric_create" => metric_create::evaluate(request),
        "metric_operation" => metric_operation::evaluate(request),
        "metric_public" => metric_operation::public_type(request),
        "grouping" => rows::grouping(request),
        "group_projection" => rows::project_group(request),
        "row_members" => rows::members(request),
        "row_fields" => rows::select_fields(request),
        "row_view" => rows::view(request),
        "metric_refine" => rows::refine(request),
        "row_union_schema" => rows::union_schema(request),
        "metric_lookup" => lookup::evaluate(request),
        "metric_apply" => lowering::apply(request),
        "metric_binary" => lowering::binary(request),
        "ir" => ir::evaluate(request),
        "dependencies" => dependencies::evaluate(request),
        "namespaces" => namespaces::evaluate(request),
        "explorer" => explorer::evaluate(request),
        operation => Err(format!("unknown TypeQL core operation {operation}").into()),
    }
}

pub(crate) fn allocate() -> Result<u64, crate::CoreError> {
    context::with(|context| context.store.allocate())
}
