use crate::{
    protocol::Explorer,
    saved::{self, DiagnosticReport, EditorOperation, EditorRead, SavedReply, SavedRequest},
    syntax::{self, Position},
    worker::Worker,
};
use serde_json::{json, Value};
use std::path::Path;
use typeql_core::read_model::{DisplayRequest, ExplorerRead, ExplorerRequest, SavedOpen};
use typeql_protocol::protocol::SavedAddress;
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
    saved::wire(diagnostic_report(worker, root, parameters)?.items)
}

pub(crate) fn diagnostic_report(
    worker: &mut Worker,
    root: &Path,
    parameters: &Value,
) -> Result<DiagnosticReport, String> {
    let uri = request_uri(parameters)?;
    let path = crate::platform::normalized(&locator_path(root, uri)?);
    match worker.evaluate_saved(root, SavedRequest::Diagnostic { path }) {
        Ok(SavedReply::Diagnostic(report)) => Ok(report),
        Ok(_) => Err("Unexpected diagnostic response".into()),
        Err(failure) if failure == crate::worker::REQUEST_CANCELLED => Err(failure),
        Err(failure) => Ok(DiagnosticReport::failure(failure)),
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

pub(crate) fn editor_position(parameters: &Value) -> Result<(&str, Position), String> {
    Ok((request_uri(parameters)?, request_position(parameters)?))
}

pub(crate) fn evaluate_request(
    worker: &mut Worker,
    root: &Path,
    operation: EditorOperation,
    uri: &str,
    position: Position,
    explorer: Option<&Explorer>,
) -> Result<Value, String> {
    let path = locator_path(root, uri)?;
    let source = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
    let (request, local_definition) = match operation {
        EditorOperation::Completion => {
            let Some(syntax) = syntax::completion(&source, position)? else {
                return Ok(operation.empty());
            };
            (
                EditorRead::completion(syntax, &path, &source, explorer),
                None,
            )
        }
        EditorOperation::Hover | EditorOperation::Definition => {
            let Some(syntax) = syntax::hover(&source, position)? else {
                return Ok(operation.empty());
            };
            let definition = if matches!(operation, EditorOperation::Definition)
                && syntax.role == syntax::HoverRole::Identifier
            {
                syntax
                    .bindings
                    .iter()
                    .rev()
                    .find(|binding| binding.name == syntax.identifier.name)
                    .and_then(|binding| source.get(..binding.declaration_start_offset))
                    .map(|prefix| Position {
                        line: prefix.bytes().filter(|b| *b == b'\n').count(),
                        character: prefix.rsplit('\n').next().unwrap().encode_utf16().count(),
                    })
            } else {
                None
            };
            (
                EditorRead::hover_or_definition(operation, &syntax, &path, &source, explorer),
                definition,
            )
        }
    };
    let SavedReply::Editor(result) = worker.evaluate_saved(root, SavedRequest::Editor(request))?
    else {
        return Err("Unexpected editor response".into());
    };
    if result.is_null() {
        if let Some(position) = local_definition {
            let uri = crate::platform::canonical_uri(uri)?;
            return Ok(json!({"uri":uri,"range":{"start":position,"end":position}}));
        }
    }
    Ok(result)
}

pub(crate) const EXPLORER_NEEDS_SAVED: &str =
    "Explorer requires a saved Name, Cell or returned dimension";
pub(crate) const EXPLORER_LOCATOR: &str = "Ссылки на выражения из редактора временно недоступны.";

pub(crate) fn evaluate_explorer(
    worker: &mut Worker,
    root: &Path,
    parameters: &Value,
) -> Result<Value, String> {
    let args: Vec<String> = serde_json::from_value(
        parameters
            .get("args")
            .cloned()
            .ok_or("Missing explorer arguments")?,
    )
    .map_err(|error| error.to_string())?;
    let request = explorer_args(&args)?;
    let contract = explorer_contract(&request);
    let reply = worker.evaluate_saved(root, SavedRequest::Explorer(Box::new(request)))?;
    explorer_wire(contract, reply)
}

pub(crate) fn explorer_contract(request: &ExplorerRequest) -> Option<&'static str> {
    match request {
        ExplorerRequest::Open(_) => Some("ExplorerOpened"),
        ExplorerRequest::Graph(request) => match **request {
            ExplorerRead::Graph => Some("RelationshipGraph"),
            ExplorerRead::Resource { .. } => Some("ExplorerResource"),
            ExplorerRead::Navigation { .. } => Some("Navigation"),
            _ => None,
        },
        _ => None,
    }
}

pub(crate) fn explorer_wire(contract: Option<&str>, reply: SavedReply) -> Result<Value, String> {
    let result = reply.wire()?;
    if let Some(contract) = contract {
        typeql_protocol::contract::validate(contract, &result)
            .map_err(|failure| format!("TypeQL wire contract: {failure}"))?;
    }
    Ok(result)
}

pub(crate) fn explorer_args(args: &[String]) -> Result<ExplorerRequest, String> {
    let mode = args.first().map(String::as_str);
    if mode == Some("--graph") {
        return Ok(ExplorerRequest::Graph(Box::new(ExplorerRead::Graph)));
    }
    if !matches!(mode, Some("--explorer" | "--compile")) {
        return Err(EXPLORER_NEEDS_SAVED.into());
    }
    let mut packet: Value = serde_json::from_str(args.get(1).map_or("{}", String::as_str))
        .map_err(|error| error.to_string())?;
    let fields = packet.as_object_mut().ok_or(EXPLORER_NEEDS_SAVED)?;
    let method = fields
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let Some(selector) = fields.get_mut("selector").and_then(Value::as_object_mut) {
        if selector.contains_key("locator") {
            return Err(EXPLORER_LOCATOR.into());
        }
        // A generation is presentation metadata. The saved address itself
        // establishes whether the Name still points to the same Cell.
        selector.remove("generation");
        if let Some(address) = selector.get("saved") {
            SavedAddress::parse(address)?;
            if selector.len() != 1 {
                return Err("Неоднозначная ссылка на сохранённое имя".into());
            }
        }
    }
    if mode == Some("--compile") || method.as_deref() == Some("display") {
        fields.remove("method");
        fields.remove("arguments");
        let request: DisplayRequest =
            serde_json::from_value(packet).map_err(|error| error.to_string())?;
        return Ok(if mode == Some("--compile") {
            ExplorerRequest::Compile(request)
        } else {
            ExplorerRequest::Display(request)
        });
    }
    if let Some(address) = fields
        .get("selector")
        .and_then(|selector| selector.get("saved"))
    {
        if method.as_deref() != Some("open") {
            return Err("Эта операция для сохранённого Cell/Name пока недоступна.".into());
        }
        let document_url = fields
            .get("documentUrl")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let options = fields
            .get("options")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| error.to_string())?;
        return Ok(ExplorerRequest::Open(SavedOpen {
            address: SavedAddress::parse(address)?,
            document_url,
            options,
        }));
    }
    serde_json::from_value(packet)
        .map(|request| ExplorerRequest::Graph(Box::new(request)))
        .map_err(|error| {
            let message = error.to_string();
            if method.is_none() || message.starts_with("unknown variant") {
                EXPLORER_NEEDS_SAVED.into()
            } else {
                format!("invalid Explorer data: {message}")
            }
        })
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
