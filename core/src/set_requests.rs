//! Set request decoding belongs above the pure set algorithms.
use serde_json::{json, Value};
/// Decode type syntax at the same boundary as expression syntax. Metadata and
/// native keys are results; the Lua adapter supplies only operations and inputs.
pub(crate) fn type_expression(value: &Value) -> Result<Value, crate::CoreError> {
    crate::context::with_sets(|engine| {
        for node in value["nodes"].as_array().into_iter().flatten() {
            engine.insert(
                serde_json::from_value(node.clone())
                    .map_err(|e| crate::CoreError::Invalid(format!("invalid set node: {e}")))?,
            )?;
        }
        Ok(())
    })?;
    let mut request = value.clone();
    request["method"] = value["$typeql_set"].clone();
    request.as_object_mut().unwrap().remove("$typeql_set");
    let result = evaluate(&request)?;
    let result = &result["value"];
    Ok(if result.is_string() {
        result.clone()
    } else {
        result["type"].clone()
    })
}
pub fn evaluate(request: &Value) -> Result<Value, crate::CoreError> {
    let mut resolved = request.clone();
    crate::catalog::resolve(&mut resolved)?;
    let request = &resolved;
    crate::context::with(|context| {
        let cell = &context.sets;
        let mut engine = cell.borrow_mut();
        for value in request["nodes"].as_array().into_iter().flatten() {
            let node: crate::sets::Node = serde_json::from_value(value.clone())
                .map_err(|v| crate::CoreError::Invalid(format!("invalid set node: {v}")))?;
            engine.insert(node)?;
        }
        let a = request["left"].as_str().unwrap_or("");
        let b = request["right"].as_str().unwrap_or("");
        Ok(match request["method"].as_str().unwrap_or("") {
            "empty" => json!(engine.is_empty(a)?),
            "subtype" => json!(engine.subtype(a, b)?),
            "disjoint" => json!(engine.disjoint(a, b)?),
            "equal" => json!(a == b || engine.subtype(a, b)? && engine.subtype(b, a)?),
            "accepts" => json!(engine.accepts(engine.node(a)?.as_ref(), &request["value"])?),
            _ => return crate::dimensions::evaluate(&mut engine, request),
        })
    })
}
