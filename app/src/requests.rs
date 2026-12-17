use crate::{
    protocol::Explorer,
    saved::{
        DiagnosticReport, EditorOperation, EditorRead, FailureReason, RequestFailure, SavedReply,
        SavedRequest,
    },
    syntax::{self, Position},
    worker::Worker,
};
use serde_json::{json, Value};
use std::path::Path;
use typeql_core::read_model::{DisplayRequest, ExplorerRequest, ObjectLookup, SavedOpen};
use typeql_protocol::protocol::SavedAddress;
#[derive(Clone, Debug)]
#[cfg(test)]
pub struct Document {
    pub text: String,
    pub version: Option<i64>,
}

pub(crate) fn diagnostic_report(
    worker: &mut Worker,
    root: &Path,
    parameters: &Value,
) -> Result<DiagnosticReport, RequestFailure> {
    let uri = request_uri(parameters)?;
    let path = crate::platform::normalized(&locator_path(root, uri)?);
    match worker.evaluate_saved(root, SavedRequest::Diagnostic { path }) {
        Ok(SavedReply::Diagnostic(report)) => Ok(report),
        Ok(_) => Err("Unexpected diagnostic response".into()),
        Err(failure) if failure.reason == FailureReason::Cancelled => Err(failure),
        Err(failure) => Ok(DiagnosticReport::failure(failure.message)),
    }
}

fn request_position(parameters: &Value) -> Result<Position, RequestFailure> {
    serde_json::from_value(
        parameters
            .get("position")
            .cloned()
            .ok_or_else(|| RequestFailure::invalid("request does not contain a position"))?,
    )
    .map_err(|failure| RequestFailure::invalid(failure.to_string()))
}

fn request_uri(parameters: &Value) -> Result<&str, RequestFailure> {
    parameters
        .pointer("/textDocument/uri")
        .and_then(Value::as_str)
        .ok_or_else(|| RequestFailure::invalid("request does not contain a document URI"))
}

pub(crate) fn editor_position(parameters: &Value) -> Result<(&str, Position), RequestFailure> {
    Ok((request_uri(parameters)?, request_position(parameters)?))
}

pub(crate) fn evaluate_request(
    worker: &mut Worker,
    root: &Path,
    operation: EditorOperation,
    uri: &str,
    position: Position,
    expected_source_hash: Option<&str>,
    explorer: Option<&Explorer>,
) -> Result<Value, RequestFailure> {
    let path = locator_path(root, uri)?;
    let source = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
    // Check the bytes used by both EditorRead and local definition lookup.
    if expected_source_hash
        .is_some_and(|hash| hash != crate::web::settings::hash(source.as_bytes()))
    {
        return Err(RequestFailure::new(
            FailureReason::InputsChanged,
            "The saved file changed while the editor request was queued",
        ));
    }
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
            let definition = if matches!(operation, EditorOperation::Definition) {
                syntax::local_definition(&source, &syntax)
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

pub(crate) fn evaluate_explorer(
    worker: &mut Worker,
    root: &Path,
    parameters: &Value,
) -> Result<Value, RequestFailure> {
    let args: Vec<String> = serde_json::from_value(
        parameters
            .get("args")
            .cloned()
            .ok_or("Missing explorer arguments")?,
    )
    .map_err(|error| error.to_string())?;
    let request = explorer_args(&args, |path| {
        current_address(path, |request| worker.evaluate_saved(root, request))
            .map_err(|failure| failure.to_string())
    })?;
    let contract = explorer_contract(&request);
    let reply = worker.evaluate_saved(root, SavedRequest::Explorer(Box::new(request)))?;
    Ok(explorer_wire(contract, reply)?)
}

pub(crate) fn explorer_contract(request: &ExplorerRequest) -> Option<&'static str> {
    matches!(request, ExplorerRequest::Open(_)).then_some("ExplorerOpened")
}

pub(crate) fn explorer_wire(contract: Option<&str>, reply: SavedReply) -> Result<Value, String> {
    let result = reply.wire()?;
    if let Some(contract) = contract {
        typeql_protocol::contract::validate(contract, &result)
            .map_err(|failure| format!("TypeQL wire contract: {failure}"))?;
    }
    Ok(result)
}

/// Why a `namespace.Name` path has no current publication to open.
pub(crate) enum NameLookup {
    Failed(RequestFailure),
    Unpublished(String),
    /// Only metrics carry the name; their keys include a declaration domain.
    NeedsDomain(String, Vec<String>),
}
impl std::fmt::Display for NameLookup {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Failed(failure) => write!(f, "{}", failure.message),
            Self::Unpublished(path) => write!(f, "Имя {path} не опубликовано"),
            Self::NeedsDomain(path, domains) => write!(
                f,
                "{path} — метрика; её ключ включает домен ({}). Откройте её по ссылке из редактора",
                domains.join(", ")
            ),
        }
    }
}
/// The current publication of the object key `(namespace, Name)`: the path's
/// last segment is the name. A metric key also needs its domain, which the
/// path cannot name, so metric names are reported rather than guessed.
pub(crate) fn current_address(
    path: &str,
    read: impl FnOnce(SavedRequest) -> Result<SavedReply, RequestFailure>,
) -> Result<SavedAddress, NameLookup> {
    let unpublished = || NameLookup::Unpublished(path.to_owned());
    let (namespace, name) = path.rsplit_once('.').ok_or_else(unpublished)?;
    let request = SavedRequest::LookupObject {
        namespace: namespace.to_owned(),
        name: name.to_owned(),
    };
    let SavedReply::ObjectLookup(result) = read(request).map_err(NameLookup::Failed)? else {
        return Err(NameLookup::Failed("Unexpected object lookup response".into()));
    };
    match result {
        ObjectLookup::Found(cell) => Ok(SavedAddress {
            cell: cell.to_string(),
            namespace: namespace.to_owned(),
            name: name.to_owned(),
            domain: None,
        }),
        ObjectLookup::Metrics(domains) => Err(NameLookup::NeedsDomain(
            path.to_owned(),
            domains.into_iter().map(|id| id.to_string()).collect(),
        )),
        ObjectLookup::Missing => Err(unpublished()),
    }
}

/// `resolve` finds the current publication of a `namespace.Name` path.
pub(crate) fn explorer_args(
    args: &[String],
    resolve: impl FnOnce(&str) -> Result<SavedAddress, String>,
) -> Result<ExplorerRequest, String> {
    let mode = args.first().map(String::as_str);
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
    let selector = fields.get("selector");
    let address = match (
        selector.and_then(|selector| selector.get("saved")),
        selector.and_then(|selector| selector.get("path")?.as_str()),
    ) {
        (Some(address), _) => Some(SavedAddress::parse(address)?),
        (None, Some(path)) if method.as_deref() == Some("open") && !path.ends_with(".lua") => {
            Some(resolve(path)?)
        }
        _ => None,
    };
    if let Some(address) = address {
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
            address,
            document_url,
            options,
        }));
    }
    Err(EXPLORER_NEEDS_SAVED.into())
}
fn locator_path(root: &Path, uri: &str) -> Result<std::path::PathBuf, String> {
    const OUTSIDE: &str = "Файл выражения находится вне рабочей области";
    let path = crate::platform::uri_path(uri)?;
    // A path outside the workspace is rejected as such before probing it, so
    // its existence is neither reported nor confused with a deleted file.
    let lexical = std::path::PathBuf::from(crate::platform::normalized(
        &crate::web::settings::resolve(root, &path),
    ));
    let lexical_root = std::path::PathBuf::from(crate::platform::normalized(root));
    let canonical_root = root.canonicalize().map_err(|e| e.to_string())?;
    if !lexical.starts_with(&lexical_root) && !lexical.starts_with(&canonical_root) {
        // An alias of the workspace (a symlinked root) still resolves inside
        // it; anything else, existing or not, is reported only as outside.
        return match path.canonicalize() {
            Ok(path) if path.starts_with(&canonical_root) => Ok(path),
            _ => Err(OUTSIDE.into()),
        };
    }
    let path = path
        .canonicalize()
        .map_err(|_| "Файл выражения удалён".to_string())?;
    if !path.starts_with(canonical_root) {
        return Err(OUTSIDE.into());
    }
    Ok(path)
}
#[cfg(test)]
mod locator_tests {
    use super::locator_path;
    #[test]
    fn paths_outside_the_workspace_are_not_reported_as_deleted() {
        let base = std::env::temp_dir().join(format!("typeql-locator-{}", uuid::Uuid::new_v4()));
        let root = base.join("project");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(base.join("outside.lua"), "return 1").unwrap();
        std::fs::write(root.join("model.lua"), "return 1").unwrap();
        let uri = |path: std::path::PathBuf| crate::platform::file_uri(&path);
        for (path, expected) in [
            (
                base.join("outside.lua"),
                "Файл выражения находится вне рабочей области",
            ),
            (
                base.join("missing.lua"),
                "Файл выражения находится вне рабочей области",
            ),
            (
                root.join("../outside.lua"),
                "Файл выражения находится вне рабочей области",
            ),
            (root.join("deleted.lua"), "Файл выражения удалён"),
        ] {
            assert_eq!(locator_path(&root, &uri(path)).unwrap_err(), expected);
        }
        #[cfg(unix)]
        {
            let alias = base.join("alias");
            std::os::unix::fs::symlink(&root, &alias).unwrap();
            assert_eq!(
                locator_path(&root, &uri(alias.join("model.lua"))).unwrap(),
                root.canonicalize().unwrap().join("model.lua")
            );
            assert_eq!(
                locator_path(&root, &uri(alias.join("deleted.lua"))).unwrap_err(),
                "Файл выражения находится вне рабочей области"
            );
        }
        assert_eq!(
            locator_path(&root, &uri(root.join("model.lua"))).unwrap(),
            root.canonicalize().unwrap().join("model.lua")
        );
        std::fs::remove_dir_all(base).unwrap();
    }
}
