//! Resolve the current lexical candidate list, then apply an unprojected winner.
//! The resolution itself is never cached by type/name: aliases, ranks and local
//! declaration identities are supplied on every lookup.
use serde_json::{json, Value};
pub(crate) fn evaluate(request: &Value) -> Result<Value, crate::CoreError> {
    let mut result = crate::set_requests::evaluate(request)?;
    let value = &result["value"];
    if value["full"] != true {
        return Ok(result);
    }
    let candidates = match value["candidates"].as_array() {
        Some(c) if c.len() == 1 => c,
        _ => return Ok(result),
    };
    let winner = &candidates[0];
    if winner["path"]
        .as_array()
        .is_none_or(|path| !path.is_empty())
    {
        return Ok(result);
    }
    let descriptor = request["declarations"]
        .as_array()
        .and_then(|d| d.iter().find(|d| d["id"] == winner["id"]))
        .ok_or("missing resolved declaration")?;
    let declaration = crate::context::with(|c| {
        c.catalog
            .borrow()
            .declarations
            .get(
                &descriptor["declaration"]
                    .as_u64()
                    .ok_or("missing declaration handle")?,
            )?
            .ok_or(crate::CoreError::Invalid(
                "unknown resolved declaration".into(),
            ))
    })?;
    let application = &declaration["application"];
    if !application.is_object() {
        return Ok(result);
    }
    let mut semantics =
        json!({"left":request["left"],"null":request["null"],"known":request["known"]});
    semantics["method"] = json!("application");
    semantics["domain"] = declaration["domain"].clone();
    semantics["result"] = declaration["result"].clone();
    for key in ["formula", "identity"] {
        semantics[key] = application[key].clone()
    }
    for key in ["dimension", "domain_chain", "builtins"] {
        semantics[key] = request["application"][key].clone()
    }
    semantics["projection"] = request["application"]["projection"].clone();
    semantics["lifted"] = descriptor["lifted"].clone();
    semantics["catalog_member"] = descriptor["catalog_member"].clone();
    let applied = crate::lowering::apply(
        &json!({"semantics":semantics,"receiver":request["receiver_metric"],"fact":request["application"]["fact"],
        "project":declaration["project"],"value":application["value"],"domain":application["domain"],"internal":application["internal"],"name":declaration["name"],
        "source_type":application["source_type"],"graph":application["graph"],"projection":request["application"]["projection_fields"]}),
    )?;
    result["value"]["applied"] = applied;
    Ok(result)
}
