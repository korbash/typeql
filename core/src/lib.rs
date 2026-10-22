//! TypeQL semantics. All inputs and outputs are data; this crate never executes
//! user formulas or asks Lua to resolve a type or render SQL.
pub use error::CoreError;
pub use formula::{Expression, Field, Operator};
use serde_json::Value;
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
use typeql_protocol::owner_lock;
mod rows;
mod type_presentation;

/// An explicitly owned semantic session for Rust embedders. Handles belong to
/// this engine and its store; independent engines never share hidden state.
pub struct Engine(std::rc::Rc<context::CoreContext>);
impl Engine {
    pub fn memory() -> Result<Self, String> {
        Ok(Self(std::rc::Rc::new(context::CoreContext::new(
            storage::Store::memory()?,
        ))))
    }
    pub fn configured() -> Result<Self, String> {
        Ok(Self(std::rc::Rc::new(context::CoreContext::configured()?)))
    }
    pub fn request(&self, request: Value) -> Result<Value, CoreError> {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.with(|| dispatch(request).map_err(CoreError::from))
        }))
        .unwrap_or_else(|failure| Err(CoreError::from_panic(failure)));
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
pub mod dependencies;
mod dimensions;
pub mod expressions;
pub mod finite;
use typeql_protocol::inputs;
mod inspection;
mod lua;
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

pub fn dispatch(mut request: Value) -> Result<Value, String> {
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
fn dispatch_data(request: &Value) -> Result<Value, String> {
    match request["operation"].as_str().unwrap_or("") {
        "control" if request["method"] == "rebind" => context::with(|c| {
            c.fail(crate::error::CoreError::Rebind);
            Ok(serde_json::json!(true))
        }),
        "storage" => context::with(|c| match request["method"].as_str().unwrap_or("") {
            method @ ("begin" | "commit" | "abort") => {
                c.command(method)?;
                Ok(serde_json::json!(true))
            }
            _ => c.store.evaluate(&request),
        }),
        "diagnostics" => diagnostics::evaluate(&request),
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
        "sets" => set_requests::evaluate(&request),
        "types" => types::evaluate(&request),
        "temporal" => temporal::evaluate(&request),
        "expressions" => expressions::evaluate(&request),
        "reverse" => reverse::evaluate(&request),
        "conformance" => conformance::evaluate(&request),
        "finite" => finite::evaluate(&request),
        "metrics" => metrics::evaluate(&request),
        "operations" => operations::evaluate(&request),
        "arena" => arena::evaluate(&request),
        "catalog" => catalog::evaluate(&request),
        "metric_create" => metric_create::evaluate(&request),
        "metric_operation" => metric_operation::evaluate(&request),
        "metric_public" => metric_operation::public_type(&request),
        "grouping" => rows::grouping(&request),
        "group_projection" => rows::project_group(&request),
        "row_members" => rows::members(&request),
        "row_fields" => rows::select_fields(&request),
        "row_view" => rows::view(&request),
        "metric_refine" => rows::refine(&request),
        "row_union_schema" => rows::union_schema(&request),
        "metric_lookup" => lookup::evaluate(&request),
        "metric_apply" => lowering::apply(&request),
        "metric_binary" => lowering::binary(&request),
        "ir" => ir::evaluate(&request),
        "dependencies" => dependencies::evaluate(&request),
        "namespaces" => namespaces::evaluate(&request),
        "explorer" => explorer::evaluate(&request),
        operation => Err(format!("unknown TypeQL core operation {operation}")),
    }
}

pub(crate) fn allocate() -> Result<u64, String> {
    context::with(|context| context.store.allocate().map_err(storage::failure))
}
