//! Set request decoding belongs above the pure set algorithms.
use serde_json::{json, Value};
pub fn evaluate(request: &Value) -> Result<Value, crate::CoreError> {
    let mut resolved = request.clone();
    crate::catalog::resolve(&mut resolved)?;
    let request = &resolved;
    crate::sets::with_wire(|engine| {
        let a = request["left"].as_str().unwrap_or("");
        let b = request["right"].as_str().unwrap_or("");
        Ok(match request["method"].as_str().unwrap_or("") {
            "empty" => json!(engine.is_empty(a)?),
            "subtype" => json!(engine.subtype(a, b)?),
            "disjoint" => json!(engine.disjoint(a, b)?),
            "equal" => json!(a == b || engine.subtype(a, b)? && engine.subtype(b, a)?),
            "accepts" => json!(engine.accepts(engine.node(a)?.as_ref(), &request["value"])?),
            _ => return crate::dimensions::evaluate(engine, request),
        })
    })
}
