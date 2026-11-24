use super::{
    settings::{resolve, Settings},
    ApiError, ApiResult,
};
use crate::{
    protocol::Explorer,
    requests::{self, evaluate_request},
    saved::{EditorOperation, FailureReason, RequestFailure, SavedRequest},
    syntax::Position,
    worker::{file_uri, Worker},
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use typeql_core::read_model::ExplorerRequest;

pub struct Contexts {
    pub settings: Settings,
    pub explorer: Explorer,
    pub workspace: Worker,
}
impl Contexts {
    pub fn new(settings: Settings, explorer: Explorer) -> Self {
        Self {
            settings,
            explorer,
            workspace: Worker::default(),
        }
    }
    pub fn set_cancellation(&mut self, flag: std::sync::Arc<std::sync::atomic::AtomicBool>) {
        self.workspace.set_cancellation(flag);
    }
    pub fn explore(&mut self, request: ExplorerRequest) -> ApiResult<Value> {
        let contract = requests::explorer_contract(&request);
        let reply = self
            .workspace
            .evaluate_saved(
                &self.settings.root,
                SavedRequest::Explorer(Box::new(request)),
            )
            .map_err(worker_error)?;
        requests::explorer_wire(contract, reply)
            .map(super::address::decorate)
            .map_err(|error| worker_error(error.into()))
    }
}
fn worker_error(error: RequestFailure) -> ApiError {
    match error.reason {
        FailureReason::InputsChanged => {
            ApiError::new(409, "Входы изменились во время запроса. Повторите запрос.")
        }
        FailureReason::TimedOut => ApiError::new(504, "LSP не успел ответить. Повторите запрос."),
        _ => ApiError::new(422, error.message),
    }
}
pub fn path(root: &Path, value: &Value) -> ApiResult<PathBuf> {
    let value = value
        .as_str()
        .filter(|v| v.ends_with(".lua") && !v.contains('\0'))
        .ok_or_else(|| ApiError::new(400, "Выберите Lua-файл проекта"))?;
    let value = if value.starts_with("file://") {
        crate::platform::uri_path(value).map_err(|e| ApiError::new(400, e))?
    } else {
        PathBuf::from(value)
    };
    let candidate = resolve(root, value);
    // Reject out-of-workspace paths before probing existence, while accepting
    // both Windows canonical \\?\ paths and ordinary editor drive paths.
    let lexical_candidate = PathBuf::from(crate::platform::normalized(&candidate));
    let lexical_root = PathBuf::from(crate::platform::normalized(root));
    if !lexical_candidate.starts_with(&lexical_root)
        || lexical_candidate == lexical_root
        || candidate
            .components()
            .any(|c| c.as_os_str() == "node_modules")
    {
        return Err(ApiError::new(403, "Файл находится вне проекта"));
    }
    // Validate every existing ancestor so a deleted leaf cannot bypass
    // the workspace boundary through a symlink.
    let ancestor = candidate
        .ancestors()
        .find(|p| p.exists())
        .ok_or_else(|| ApiError::new(404, "Файл не найден"))?;
    let canonical_ancestor = ancestor.canonicalize().map_err(ApiError::internal)?;
    let canonical_root = root.canonicalize().map_err(ApiError::internal)?;
    if !canonical_ancestor.starts_with(&canonical_root) {
        return Err(ApiError::new(403, "Файл находится вне проекта"));
    }
    let relative = candidate.strip_prefix(ancestor).unwrap();
    let canonical = if relative.as_os_str().is_empty() {
        canonical_ancestor
    } else {
        canonical_ancestor.join(relative)
    };
    // Keep workspace-relative paths even if the project itself was opened via a symlink.
    Ok(root.join(canonical.strip_prefix(canonical_root).unwrap()))
}
pub(super) const MAX_SOURCE_BYTES: usize = 1024 * 1024;

fn read_source(path: &Path) -> ApiResult<String> {
    let source = std::fs::read_to_string(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ApiError::new(404, "Файл не найден")
        } else if path.is_dir() {
            ApiError::new(400, "Выберите Lua-файл проекта, а не каталог")
        } else if error.kind() == std::io::ErrorKind::InvalidData {
            ApiError::new(422, "Файл не в кодировке UTF-8")
        } else {
            ApiError::internal(error)
        }
    })?;
    if source.len() > MAX_SOURCE_BYTES {
        return Err(ApiError::new(413, "Файл слишком велик для просмотра"));
    }
    Ok(source)
}

pub fn file(settings: &Settings, value: &Value) -> ApiResult<Value> {
    let path = path(&settings.root, value)?;
    let source = read_source(&path)?;
    let relative = crate::platform::normalized(path.strip_prefix(&settings.root).unwrap());
    Ok(json!({"path":relative,"source":source}))
}

pub fn list(settings: &Settings) -> ApiResult<Value> {
    // Respect project ignore files without requiring an external rg binary.
    let mut files = Vec::new();
    for entry in ignore::WalkBuilder::new(&settings.root)
        .require_git(false)
        .filter_entry(|entry| {
            !matches!(entry.file_name().to_str(), Some("node_modules" | "target"))
        })
        .build()
    {
        let entry = entry.map_err(ApiError::internal)?;
        if entry.file_type().is_some_and(|kind| kind.is_file())
            && entry.path().extension().is_some_and(|ext| ext == "lua")
        {
            files.push(crate::platform::normalized(
                entry.path().strip_prefix(&settings.root).unwrap(),
            ));
        }
    }
    files.sort();
    Ok(json!(files))
}
pub struct EditorRequest {
    pub key: String,
    operation: EditorOperation,
    uri: String,
    position: Position,
}
pub fn prepare(settings: &Settings, input: Value) -> ApiResult<EditorRequest> {
    let operation = input["operation"].as_str().unwrap_or_default();
    let action = EditorOperation::parse(operation)
        .ok_or_else(|| ApiError::new(400, "Неизвестная операция LSP"))?;
    let path = path(&settings.root, &input["path"])?;
    let source = read_source(&path)?;
    let position = serde_json::from_value::<Position>(input["position"].clone())
        .map_err(|_| ApiError::new(400, "Некорректная позиция в файле"))?;
    let lines: Vec<_> = source.split('\n').collect();
    if lines
        .get(position.line)
        .is_none_or(|line| position.character > line.encode_utf16().count())
    {
        return Err(ApiError::new(400, "Некорректная позиция в файле"));
    }
    if let Some(snippet) = input.get("snippet").filter(|v| !v.is_null()) {
        let matches = snippet["code"]
            .as_str()
            .zip(super::integer(&snippet["line"]))
            .is_some_and(|(code, n)| {
                n > 0
                    && (n as usize - 1 + code.split('\n').count()) <= lines.len()
                    && lines[n as usize - 1..n as usize - 1 + code.split('\n').count()].join("\n")
                        == code
            });
        if !matches {
            return Err(ApiError::new(
                409,
                "Фрагмент отличается от файла. Откройте полный файл для актуальных подсказок.",
            ));
        }
    }
    let uri = file_uri(&path);
    Ok(EditorRequest {
        key: json!([operation, uri, input["position"]]).to_string(),
        operation: action,
        uri,
        position,
    })
}
impl EditorRequest {
    pub fn execute(self, contexts: &mut Contexts) -> ApiResult<Value> {
        evaluate_request(
            &mut contexts.workspace,
            &contexts.settings.root,
            self.operation,
            &self.uri,
            self.position,
            Some(&contexts.explorer),
        )
        .map_err(worker_error)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_directory_or_non_utf8_file_is_a_client_error_not_an_internal_one() {
        let root = std::env::temp_dir().join(format!("typeql-code-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("models.lua")).unwrap();
        std::fs::write(root.join("typeql.json"), "{}").unwrap();
        std::fs::write(root.join("latin1.lua"), b"-- caf\xe9\n").unwrap();
        let settings = Settings::with_environment(&root, Default::default()).unwrap();
        for (file, expected) in [
            (
                "models.lua",
                (400, "Выберите Lua-файл проекта, а не каталог"),
            ),
            ("latin1.lua", (422, "Файл не в кодировке UTF-8")),
        ] {
            let error = super::file(&settings, &json!(file)).unwrap_err();
            assert_eq!((error.status, error.message.as_str()), expected);
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
