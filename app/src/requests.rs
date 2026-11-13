use crate::{
    protocol::Explorer,
    syntax::{self, Position},
    worker::Worker,
};
use serde_json::{json, Value};
use std::path::Path;
#[derive(Clone, Debug)]
#[cfg(test)]
pub struct Document {
    pub text: String,
    pub version: Option<i64>,
    pub probe_offsets: Vec<usize>,
}

/// Check a saved document against the workspace revision.
/// Failure is diagnostic data; cancellation is handled by the request queue.
pub fn evaluate_diagnostic(
    worker: &mut Worker,
    root: &Path,
    parameters: &Value,
) -> Result<Value, String> {
    diagnostic_report(worker, root, parameters).map(|packet| packet["items"].clone())
}

pub(crate) fn diagnostic_report(
    worker: &mut Worker,
    root: &Path,
    parameters: &Value,
) -> Result<Value, String> {
    let uri = request_uri(parameters)?;
    locator_path(root, uri)?;
    match worker.evaluate(
        root,
        "diagnostic",
        json!({"uri":crate::platform::canonical_uri(uri)?}),
        None,
    ) {
        Ok(items) => Ok(items),
        Err(failure) if failure == crate::worker::REQUEST_CANCELLED => Err(failure),
        Err(failure) => Ok(
            json!({"items":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},"severity":1,"source":"TypeQL","message":failure}]}),
        ),
    }
}

fn request_position(parameters: &Value) -> Result<Position, String> {
    serde_json::from_value(
        parameters
            .get("position")
            .cloned()
            .ok_or_else(|| "request does not contain a position".to_string())?,
    )
    .map_err(|failure| failure.to_string())
}

fn request_uri(parameters: &Value) -> Result<&str, String> {
    parameters
        .pointer("/textDocument/uri")
        .and_then(Value::as_str)
        .ok_or_else(|| "request does not contain a document URI".to_string())
}

pub fn evaluate_request(
    worker: &mut Worker,
    root: &Path,
    operation: &str,
    parameters: &Value,
    explorer: Option<&Explorer>,
) -> Result<Value, String> {
    let uri = request_uri(parameters)?;
    let source = std::fs::read_to_string(locator_path(root, uri)?).map_err(|e| e.to_string())?;
    let position = request_position(parameters)?;
    let syntax = if operation != "completion" {
        serde_json::to_value(syntax::hover(&source, position)?)
    } else {
        serde_json::to_value(syntax::completion(&source, position)?)
    }
    .map_err(|failure| failure.to_string())?;
    if syntax.is_null() {
        return Ok(if operation == "completion" {
            json!({ "isIncomplete": false, "items": [] })
        } else {
            Value::Null
        });
    }
    let uri = crate::platform::canonical_uri(uri)?;
    let result = worker.evaluate(
        root,
        operation,
        json!({
            "source":source,
            "position": position,
            "uri": uri,
            "syntax": syntax,
            "locator": locator(&uri, position, &syntax),
        }),
        explorer,
    )?;
    if operation == "definition" && result.is_null() && syntax["role"] == "identifier" {
        let name = syntax["identifier"]["name"].as_str();
        if let Some(binding) = syntax["bindings"]
            .as_array()
            .into_iter()
            .flatten()
            .rev()
            .find(|b| b["name"].as_str() == name)
        {
            if let Some(offset) = binding["declaration_start_offset"]
                .as_u64()
                .filter(|o| *o <= source.len() as u64)
            {
                let prefix = &source[..offset as usize];
                let line = prefix.bytes().filter(|b| *b == b'\n').count();
                let character = prefix.rsplit('\n').next().unwrap().encode_utf16().count();
                return Ok(
                    json!({"uri":uri,"range":{"start":{"line":line,"character":character},"end":{"line":line,"character":character}}}),
                );
            }
        }
    }
    Ok(result)
}

/// Saved-model requests use the same dispatch for stdio LSP and HTTP.
/// The caller forwards to the workspace owner.
pub fn evaluate_explorer(
    worker: &mut Worker,
    root: &Path,
    parameters: Value,
    explorer: Option<&Explorer>,
) -> Result<Value, String> {
    let request = prepare_explorer(root, &parameters)?;
    worker.evaluate(root, "explorer", request, explorer)
}

fn anchor(syntax: &Value) -> String {
    use std::hash::{Hash, Hasher};
    let bindings: Vec<_> = syntax["bindings"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|b| json!([b["name"], b["declaration_start_offset"]]))
        .collect();
    let scopes: Vec<_> = syntax["lexical_scopes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| {
            s["start_line"].as_u64().unwrap_or(0)
                <= syntax["identifier"]["range"]["start"]["line"]
                    .as_u64()
                    .unwrap_or(0)
                    + 1
                && s["end_line"].as_u64().unwrap_or(0)
                    > syntax["identifier"]["range"]["start"]["line"]
                        .as_u64()
                        .unwrap_or(0)
        })
        .map(|s| json!([s["start_byte"], s["parent"]]))
        .collect();
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    json!([
        syntax["identifier"],
        syntax["role"],
        syntax["expression"],
        syntax["receiver"],
        bindings,
        scopes
    ])
    .to_string()
    .hash(&mut hash);
    format!("{:016x}", hash.finish())
}
fn locator(uri: &str, position: Position, syntax: &Value) -> Value {
    json!({"uri":uri,"position":position,"anchor":anchor(syntax)})
}
fn prepare_explorer(root: &Path, params: &Value) -> Result<Value, String> {
    let mut request = params.clone();
    let args = params["args"]
        .as_array()
        .ok_or("Missing explorer arguments")?;
    if matches!(
        args.first().and_then(Value::as_str),
        Some("--explorer" | "--compile")
    ) {
        let packet: Value =
            serde_json::from_str(args.get(1).and_then(Value::as_str).unwrap_or("{}"))
                .map_err(|e| e.to_string())?;
        if let Some(loc) = packet["selector"].get("locator") {
            let uri = loc["uri"].as_str().ok_or("Missing expression file")?;
            let source =
                std::fs::read_to_string(locator_path(root, uri)?).map_err(|e| e.to_string())?;
            let position: Position =
                serde_json::from_value(loc["position"].clone()).map_err(|e| e.to_string())?;
            let syntax = serde_json::to_value(
                syntax::hover(&source, position)?
                    .ok_or("Выражение удалено. Создайте ссылку заново из редактора.")?,
            )
            .map_err(|e| e.to_string())?;
            if loc["anchor"].as_str() != Some(anchor(&syntax).as_str()) {
                return Err(
                    "Выражение изменилось или переместилось. Создайте ссылку заново из редактора."
                        .into(),
                );
            }
            request["target"] =
                json!({"uri":uri,"source":source,"position":position,"syntax":syntax});
        }
    }
    Ok(request)
}
fn locator_path(root: &Path, uri: &str) -> Result<std::path::PathBuf, String> {
    let path = crate::platform::uri_path(uri)?;
    let path = path
        .canonicalize()
        .map_err(|_| "Файл выражения удалён".to_string())?;
    if !path.starts_with(root.canonicalize().map_err(|e| e.to_string())?) {
        return Err("Expression file is outside the workspace".into());
    }
    Ok(path)
}
