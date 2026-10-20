//! TypeQL semantics. All inputs and outputs are data; this crate never executes
//! user formulas or asks Lua to resolve a type or render SQL.
use serde_json::Value;
mod allocations;
mod arena;
mod arena_transform;
mod catalog;
mod context;
mod diagnostics;
mod explorer;
mod formula;
mod inference;
mod ir;
mod lookup;
mod lowering;
mod metric_create;
mod metric_operation;
mod owner_lock;
mod rows;
mod type_presentation;

pub mod conformance;
pub mod dependencies;
mod dimensions;
pub mod expressions;
pub mod finite;
mod inputs;
mod inspection;
mod lua;
mod membership;
pub mod metrics;
pub mod namespaces;
mod operations;
pub mod reverse;
mod semantics;
pub mod sets;
mod sources;
pub mod sql;
mod storage;
pub mod temporal;
pub mod types;

pub fn dispatch(mut request: Value) -> Result<Value, String> {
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
        "storage" => context::with(|c| match request["method"].as_str().unwrap_or("") {
            method @ ("begin" | "commit" | "abort") => {
                c.command(method)?;
                Ok(serde_json::json!(true))
            }
            _ => c.store.evaluate(&request),
        }),
        "diagnostics" => diagnostics::evaluate(&request),
        "allocate" => Ok(serde_json::json!(allocate())),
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
        "sets" => sets::evaluate(&request),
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

pub(crate) fn allocate() -> u64 {
    context::with(|context| {
        context
            .store
            .allocate()
            .unwrap_or_else(|error| panic!("{error}"))
    })
}
