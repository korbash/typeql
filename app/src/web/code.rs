use super::{
    settings::{hash, resolve, Settings},
    ApiError, ApiResult,
};
use crate::{
    protocol::Explorer,
    requests::{self, evaluate_request},
    saved::{EditorOperation, FailureReason, RequestFailure, SavedRequest},
    syntax::{byte_offset, Position},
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
impl Contexts {
    pub fn current_address(
        &mut self,
        path: &str,
    ) -> ApiResult<typeql_protocol::protocol::SavedAddress> {
        let root = &self.settings.root;
        requests::current_address(path, |request| self.workspace.evaluate_saved(root, request))
            .map_err(|lookup| match lookup {
                requests::NameLookup::Failed(failure) => worker_error(failure),
                requests::NameLookup::Unpublished(_) => ApiError::new(404, lookup.to_string()),
                requests::NameLookup::NeedsDomain(..) => ApiError::new(422, lookup.to_string()),
            })
    }
}
pub(super) fn worker_error(error: RequestFailure) -> ApiError {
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
    let path = root.join(canonical.strip_prefix(canonical_root).unwrap());
    let workspace = crate::workspace::Workspace::load(root).map_err(ApiError::internal)?;
    if workspace.module_name(&path).is_none() {
        return Err(ApiError::new(403, "Файл не является модулем проекта"));
    }
    Ok(path)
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
    Ok(json!({"path":relative,"source":source,"sourceHash":hash(source.as_bytes())}))
}

pub fn list(settings: &Settings) -> ApiResult<Value> {
    let workspace =
        crate::workspace::Workspace::load(&settings.root).map_err(ApiError::internal)?;
    // Enumerate the same modules as the saved builder, without reading a
    // metadata stamp for every file or applying VCS or hidden-file filters.
    let mut files = Vec::new();
    let root = workspace.root.clone();
    let entries = ignore::WalkBuilder::new(&root)
        .standard_filters(false)
        .filter_entry(move |entry| {
            let path = entry.path();
            match entry.file_type() {
                Some(kind) if kind.is_dir() => workspace.project_path(path),
                Some(kind) if kind.is_file() => workspace.module_name(path).is_some(),
                _ => false,
            }
        })
        .build();
    for entry in entries {
        let entry = entry.map_err(ApiError::internal)?;
        if entry.file_type().is_some_and(|kind| kind.is_file()) {
            let path = entry.path().strip_prefix(&root).map_err(ApiError::internal)?;
            files.push(crate::platform::normalized(path));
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
    source_hash: String,
}

fn matches_snippet(source: &str, offset: usize, snippet: &Value) -> bool {
    let Some(code) = snippet["code"].as_str() else {
        return false;
    };
    let Some(line) = super::integer(&snippet["line"])
        .and_then(|line| line.checked_sub(1))
        .and_then(|line| usize::try_from(line).ok())
    else {
        return false;
    };
    let Ok(start) = byte_offset(source, Position { line, character: 0 }) else {
        return false;
    };
    // The final line separator is outside the snippet. Keep all internal
    // line endings verbatim so offsets refer to the exact saved text.
    source[start..].strip_prefix(code).is_some_and(|rest| {
        (start..=start + code.len()).contains(&offset)
            && (rest.is_empty() || rest.starts_with('\n') || rest.starts_with("\r\n"))
    })
}

pub fn prepare(settings: &Settings, input: Value) -> ApiResult<EditorRequest> {
    let operation = input["operation"].as_str().unwrap_or_default();
    let action = EditorOperation::parse(operation)
        .ok_or_else(|| ApiError::new(400, "Неизвестная операция LSP"))?;
    let path = path(&settings.root, &input["path"])?;
    let source = read_source(&path)?;
    let source_hash = hash(source.as_bytes());
    let snippet = input.get("snippet").filter(|v| !v.is_null());
    if snippet.is_none() && input["sourceHash"].as_str() != Some(&source_hash) {
        return Err(ApiError::new(
            409,
            "Файл изменился. Откройте его заново для актуальных подсказок.",
        ));
    }
    let position = serde_json::from_value::<Position>(input["position"].clone())
        .map_err(|_| ApiError::new(400, "Некорректная позиция в файле"))?;
    let offset = byte_offset(&source, position)
        .map_err(|_| ApiError::new(400, "Некорректная позиция в файле"))?;
    if snippet.is_some_and(|snippet| !matches_snippet(&source, offset, snippet)) {
        return Err(ApiError::new(
            409,
            "Фрагмент отличается от файла. Откройте полный файл для актуальных подсказок.",
        ));
    }
    let uri = file_uri(&path);
    Ok(EditorRequest {
        key: json!([operation, uri, position, source_hash]).to_string(),
        operation: action,
        uri,
        position,
        source_hash,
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
            Some(&self.source_hash),
            Some(&contexts.explorer),
        )
        .map_err(worker_error)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_snippets_cannot_navigate_or_coalesce_across_saves() {
        let root = std::env::temp_dir().join(format!("typeql-code-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("typeql.json"), "{}").unwrap();
        let settings = Settings::with_environment(&root, Default::default()).unwrap();
        let path = root.join("model.lua");
        let input = json!({
            "operation": "definition", "path": "model.lua",
            "position": {"line": 1, "character": 7},
            "snippet": {"line": 2, "code": "return name"}
        });
        std::fs::write(&path, "local name = 1\nreturn name\n").unwrap();
        let queued = prepare(&settings, input.clone()).unwrap();
        assert_eq!(queued.key, prepare(&settings, input.clone()).unwrap().key);

        // The snippet is unchanged but now refers to a different binding.
        std::fs::write(&path, "local other, name = 1, 2\nreturn name\n").unwrap();
        let current = prepare(&settings, input.clone()).unwrap();
        assert_ne!(queued.key, current.key);
        let mut full_file = input;
        full_file["snippet"] = Value::Null;
        assert_eq!(
            prepare(&settings, full_file.clone()).err().unwrap().status,
            409
        );
        full_file["sourceHash"] =
            file(&settings, &json!("model.lua")).unwrap()["sourceHash"].clone();
        let full = prepare(&settings, full_file.clone()).unwrap();
        assert_eq!(current.key, full.key);
        let mut contexts = Contexts::new(
            settings,
            Explorer {
                url: "http://localhost:4310".into(),
                directory: root.to_string_lossy().into_owned(),
                access_token: None,
            },
        );
        assert_eq!(queued.execute(&mut contexts).unwrap_err().status, 409);

        // A save replacing the clicked line must fail before syntax lookup.
        std::fs::write(&path, "local other = 1\nreturn other\n").unwrap();
        assert_eq!(current.execute(&mut contexts).unwrap_err().status, 409);
        assert_eq!(full.execute(&mut contexts).unwrap_err().status, 409);
        assert_eq!(
            prepare(&contexts.settings, full_file).err().unwrap().status,
            409
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn snippets_match_whole_crlf_lines_at_utf16_positions() {
        let code = "  local tag = '😀' .. item\r\n  return tag -- comment";
        let source = format!("-- header\r\n{code}\r\n-- next\r\n");
        let position = Position {
            line: 1,
            character: "  local tag = '😀' .. ".encode_utf16().count(),
        };
        let offset = byte_offset(&source, position).unwrap();
        assert!(source[offset..].starts_with("item"));
        let snippet = |text: &str| json!({"line": 2, "code": text});
        assert!(matches_snippet(&source, offset, &snippet(code)));
        assert!(!matches_snippet(&source, 0, &snippet(code)));
        for stale in [
            code.trim_start(),
            code.trim_end_matches(" -- comment"),
            &code.replace("\r\n", "\n"),
        ] {
            assert!(!matches_snippet(&source, offset, &snippet(stale)));
        }
    }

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
