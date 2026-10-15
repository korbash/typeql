use crate::{
    protocol::Explorer,
    syntax::{self, Position},
    worker::Worker,
};
use serde_json::{json, Value};
use std::{collections::HashMap, path::Path};
#[derive(Clone, Debug)]
pub struct Document {
    pub text: String,
    pub version: Option<i64>,
    pub probe_offsets: Vec<usize>,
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
    documents: &HashMap<String, Document>,
    operation: &str,
    parameters: &Value,
    explorer: Option<&Explorer>,
) -> Result<Value, String> {
    let uri = request_uri(parameters)?;
    let document = documents
        .get(uri)
        .ok_or_else(|| format!("document is not open: {uri}"))?;
    let position = request_position(parameters)?;
    let syntax = if operation != "completion" {
        serde_json::to_value(syntax::hover(&document.text, position)?)
    } else {
        serde_json::to_value(syntax::completion(&document.text, position)?)
    }
    .map_err(|failure| failure.to_string())?;
    if syntax.is_null() {
        return Ok(if operation == "completion" {
            json!({ "isIncomplete": false, "items": [] })
        } else {
            Value::Null
        });
    }
    let mut overlays: Vec<_> = documents
        .iter()
        .filter(|(uri, _)| uri.ends_with(".lua"))
        .map(|(uri, document)| {
            json!({
                "uri": uri, "source": document.text, "probe_offsets": document.probe_offsets,
            })
        })
        .collect();
    if let Some(source) = syntax.get("runtime_source").and_then(Value::as_str) {
        for overlay in &mut overlays {
            if overlay["uri"].as_str() == Some(uri) {
                overlay["source"] = json!(source);
                overlay["probe_offsets"] = syntax["probe_offsets"].clone();
            }
        }
    }
    overlays.sort_by(|left, right| left["uri"].as_str().cmp(&right["uri"].as_str()));
    worker.evaluate(
        root,
        operation,
        json!({
            "source": document.text,
            "position": position,
            "uri": uri,
            "syntax": syntax,
            "locator": locator(uri, position, &syntax, parameters["editorProvider"].as_str()),
        }),
        json!(overlays),
        explorer,
    )
}

/// Saved-model requests use the same dispatch for stdio LSP and HTTP.
/// The caller owns the worker, independently from editor overlay contexts.
pub fn evaluate_explorer(
    worker: &mut Worker,
    root: &Path,
    parameters: Value,
    explorer: Option<&Explorer>,
) -> Result<Value, String> {
    let (request, overlays) = prepare_explorer(root, &parameters, &HashMap::new())?;
    worker.evaluate(root, "explorer", request, overlays, explorer)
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
fn locator(uri: &str, position: Position, syntax: &Value, provider: Option<&str>) -> Value {
    json!({"uri":uri,"position":position,"anchor":anchor(syntax),"provider":provider})
}
fn prepare_explorer(
    root: &Path,
    params: &Value,
    documents: &HashMap<String, Document>,
) -> Result<(Value, Value), String> {
    let mut request = params.clone();
    // An explicit buffer list belongs to the selected editor owner. Do not
    // blend it with this LSP's web drafts: closing an external buffer must
    // return to disk, even when a separate web draft has the same URI.
    let mut overlays: Vec<Value> = if params.get("buffers").is_some() {
        Vec::new()
    } else {
        documents
            .iter()
            .map(|(uri, d)| json!({"uri":uri,"source":d.text,"probe_offsets":d.probe_offsets}))
            .collect()
    };
    if let Some(buffers) = params["buffers"].as_array() {
        for buffer in buffers {
            let source = buffer["source"].as_str().ok_or("Invalid editor buffer")?;
            let mut buffer = buffer.clone();
            buffer["probe_offsets"] = json!(syntax::probe_offsets(source)?);
            overlays.retain(|o| o["uri"] != buffer["uri"]);
            overlays.push(buffer);
        }
    }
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
            let source = overlays
                .iter()
                .find(|o| o["uri"] == uri)
                .and_then(|o| o["source"].as_str())
                .map(str::to_owned)
                .map(Ok)
                .unwrap_or_else(|| {
                    std::fs::read_to_string(locator_path(root, uri)?).map_err(|e| e.to_string())
                })?;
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
    // Saved buffers already use the worker's captured disk scopes. An unchanged
    // consumer outside lua/ must not turn a warm workspace into a new generation.
    // Local target evaluation receives its current source above; retain all
    // genuinely unsaved buffers so imported dependencies still see editor changes.
    overlays.retain(|o| {
        let saved = o["uri"]
            .as_str()
            .and_then(|uri| locator_path(root, uri).ok())
            .and_then(|path| std::fs::read_to_string(path).ok());
        saved.as_deref() != o["source"].as_str()
    });
    overlays.sort_by(|a, b| a["uri"].as_str().cmp(&b["uri"].as_str()));
    Ok((request, json!(overlays)))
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
