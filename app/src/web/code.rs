use super::{
    settings::{resolve, Settings},
    ApiError, ApiResult,
};
use crate::{
    protocol::Explorer,
    requests::{evaluate_explorer, evaluate_request, Document},
    worker::{file_uri, Worker},
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

pub(crate) type SnapshotReader =
    std::sync::Arc<std::sync::RwLock<Option<(crate::engine_host::Host, u64)>>>;
pub struct Contexts {
    pub(crate) reader: SnapshotReader,
    pub settings: Settings,
    pub explorer: Explorer,
    pub workspace: Worker,
    editors: HashMap<String, EditorContext>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
struct EditorContext {
    worker: Worker,
    documents: crate::live::Documents,
    bridge: crate::live::Bridge,
    used: std::time::Instant,
}
impl Contexts {
    pub fn new(settings: Settings, explorer: Explorer) -> Self {
        Self {
            reader: Default::default(),
            settings,
            explorer,
            workspace: Worker::default(),
            editors: HashMap::new(),
            cancel: Default::default(),
        }
    }
    pub fn set_cancellation(&mut self, flag: std::sync::Arc<std::sync::atomic::AtomicBool>) {
        self.cancel = flag.clone();
        self.workspace.set_cancellation(flag.clone());
        for context in self.editors.values_mut() {
            context.worker.set_cancellation(flag.clone());
        }
    }
    pub fn explore(&mut self, args: Vec<String>, locator: Option<&Value>) -> ApiResult<Value> {
        let (overlays, environment) = provider_context(&self.settings, locator)?;
        let provider = locator
            .and_then(|l| l["provider"].as_str())
            .map(str::to_owned);
        let root = self.settings.root.clone();
        let explorer = self.explorer.clone();
        // The saved reader retains the workspace pool. A provider must never
        // rebind that pool to its private buffers while HTTP snapshots read it.
        let worker = if let Some(provider) = &provider {
            &mut self.editor_context(&format!("editor:{provider}"))?.worker
        } else {
            &mut self.workspace
        };
        worker.set_environment(environment);
        let result=evaluate_explorer(
            worker,
            &root,
            json!({"args":args,"buffers":overlays.iter().map(|(path,source)| json!({"uri":file_uri(path),"source":source})).collect::<Vec<_>>()}),
            Some(&explorer),
        )
        .map(|value| super::address::decorate(value, provider.as_deref()))
        .map_err(worker_error);
        if provider.is_none() {
            *self.reader.write().unwrap() = self.workspace.read_handle();
        }
        result
    }
    fn editor_context(&mut self, key: &str) -> ApiResult<&mut EditorContext> {
        if !self.editors.contains_key(key) {
            if self.editors.len() >= 64 {
                if let Some(oldest) = self
                    .editors
                    .iter()
                    .min_by_key(|(_, c)| c.used)
                    .map(|(k, _)| k.clone())
                {
                    self.editors.remove(&oldest);
                }
            }
            let documents = crate::live::Documents::default();
            let bridge = crate::live::serve(&self.settings.root, documents.clone())
                .map_err(ApiError::internal)?;
            let mut worker = Worker::default();
            worker.configure_editor_policy();
            worker.set_cancellation(self.cancel.clone());
            self.editors.insert(
                key.to_owned(),
                EditorContext {
                    worker,
                    documents,
                    bridge,
                    used: std::time::Instant::now(),
                },
            );
        }
        let context = self.editors.get_mut(key).unwrap();
        context.used = std::time::Instant::now();
        Ok(context)
    }
}
fn worker_error(error: String) -> ApiError {
    if error == crate::worker::INPUTS_CHANGED {
        ApiError::new(409, "Входы изменились во время запроса. Повторите запрос.")
    } else if error == "Lua worker timed out" {
        ApiError::new(504, "LSP не успел ответить. Повторите запрос.")
    } else {
        ApiError::new(422, error)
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
    // Open buffers can name files not yet saved (or deleted on disk). Validate
    // every existing ancestor so a missing leaf cannot bypass symlink checks.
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
pub fn buffers(
    settings: &Settings,
    locator: Option<&Value>,
) -> ApiResult<std::collections::BTreeMap<PathBuf, String>> {
    provider_context(settings, locator).map(|(buffers, _)| buffers)
}
fn provider_context(
    settings: &Settings,
    locator: Option<&Value>,
) -> ApiResult<(std::collections::BTreeMap<PathBuf, String>, Option<Value>)> {
    use std::io::Read;
    let Some(provider) = locator.and_then(|l| l["provider"].as_str()) else {
        return Ok((Default::default(), None));
    };
    if !super::matches(r"^http://127\.0\.0\.1:[1-9]\d{0,4}/[a-f0-9]{64}$", provider) {
        return Err(ApiError::new(400, "Некорректный контекст редактора"));
    }
    let closed = || {
        ApiError::new(
            409,
            "Контекст редактора закрыт или недоступен. Создайте ссылку заново из редактора.",
        )
    };
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(3))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| closed())?;
    let response = client
        .get(provider)
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|_| closed())?;
    let mut bytes = Vec::new();
    response
        .take(8 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| closed())?;
    if bytes.len() > 8 * 1024 * 1024 {
        return Err(ApiError::new(413, "Too many editor buffers"));
    }
    let data: Value = serde_json::from_slice(&bytes).map_err(|_| closed())?;
    let owner = data["root"]
        .as_str()
        .and_then(|root| Path::new(root).canonicalize().ok());
    if owner.as_ref() != Some(&settings.root.canonicalize().map_err(ApiError::internal)?) {
        return Err(ApiError::new(403, "Контекст принадлежит другому проекту"));
    }
    let list = data["buffers"]
        .as_array()
        .filter(|b| b.len() <= 64)
        .ok_or_else(|| ApiError::new(413, "Too many editor buffers"))?;
    let mut result = std::collections::BTreeMap::new();
    for buffer in list {
        let source = buffer["source"]
            .as_str()
            .filter(|s| s.len() <= 1024 * 1024)
            .ok_or_else(|| ApiError::new(413, "Некорректный буфер Lua"))?;
        result.insert(path(&settings.root, &buffer["uri"])?, source.to_owned());
    }
    let mut environment =
        crate::input_provider::lookup(&settings.root, provider).map_err(|_| closed())?;
    let workspace =
        crate::workspace::Workspace::load(&settings.root).map_err(ApiError::internal)?;
    let model =
        crate::model_builder::ModelBuilder::shared(workspace).map_err(ApiError::internal)?;
    environment["hashes"] = model
        .host
        .environment_projection(&environment)
        .map_err(ApiError::internal)?["hashes"]
        .clone();
    let environment = Some(environment);
    Ok((result, environment))
}
pub fn file(settings: &Settings, value: &Value, locator: Option<&Value>) -> ApiResult<Value> {
    let path = path(&settings.root, value)?;
    let overlays = buffers(settings, locator)?;
    let source = overlays.get(&path).cloned().map(Ok).unwrap_or_else(|| {
        std::fs::read_to_string(&path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                ApiError::new(404, "Файл не найден")
            } else {
                ApiError::internal(error)
            }
        })
    })?;
    if source.len() > 1024 * 1024 {
        return Err(ApiError::new(413, "Файл слишком велик для просмотра"));
    }
    Ok(
        json!({"path":crate::platform::normalized(path.strip_prefix(&settings.root).unwrap()),"source":source,"saved":false}),
    )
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
    operation: String,
    parameters: Value,
    documents: HashMap<String, Document>,
    environment: Option<Value>,
    pub context: String,
}
pub fn prepare(settings: &Settings, input: Value) -> ApiResult<EditorRequest> {
    let operation = input["operation"]
        .as_str()
        .filter(|s| ["hover", "completion", "definition"].contains(s))
        .ok_or_else(|| ApiError::new(400, "Неизвестная операция LSP"))?
        .to_owned();
    let locator = input.get("locator").filter(|l| !l.is_null());
    let file = match file(settings, &input["path"], locator) {
        Ok(file) => file,
        Err(error) if error.status == 404 && input["source"].is_string() => {
            let path = path(&settings.root, &input["path"])?;
            json!({"path":crate::platform::normalized(path.strip_prefix(&settings.root).unwrap()),"source":""})
        }
        Err(error) => return Err(error),
    };
    let source = if input["source"].is_null() {
        &file["source"]
    } else {
        &input["source"]
    };
    fn valid_source(v: &Value) -> ApiResult<&str> {
        v.as_str()
            .filter(|s| s.encode_utf16().count() <= 1024 * 1024)
            .ok_or_else(|| ApiError::new(400, "Некорректный буфер Lua"))
    }
    let source = valid_source(source)?.to_owned();
    let lines: Vec<_> = source.split('\n').collect();
    let position = &input["position"];
    let line_number = super::integer(&position["line"]);
    let character = super::integer(&position["character"]);
    let line = line_number.and_then(|n| lines.get(n as usize));
    if line
        .zip(character)
        .is_none_or(|(s, c)| c > s.encode_utf16().count() as u64)
    {
        return Err(ApiError::new(400, "Некорректная позиция в файле"));
    }
    let position = json!({"line":line_number.unwrap(),"character":character.unwrap()});
    if !input["snippet"].is_null() {
        let snippet = &input["snippet"];
        let matches = snippet["code"]
            .as_str()
            .zip(super::integer(&snippet["line"]))
            .is_some_and(|(code, n)| {
                n > 0
                    && n <= lines.len() as u64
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
    let (mut overlays, environment) = provider_context(settings, locator)?;
    if let Some(buffers) = input.get("buffers") {
        let buffers = buffers
            .as_object()
            .filter(|m| m.len() <= 64)
            .ok_or_else(|| ApiError::new(400, "Некорректные буферы редактора"))?;
        for (name, text) in buffers {
            overlays.insert(
                path(&settings.root, &json!(name))?,
                valid_source(text)?.to_owned(),
            );
        }
    }
    let path = settings.root.join(file["path"].as_str().unwrap());
    let uri = file_uri(&path);
    let provider = if file["source"].as_str() == Some(source.as_str()) {
        locator
            .and_then(|l| l["provider"].as_str())
            .map(str::to_owned)
    } else {
        None
    };
    overlays.insert(path, source);
    let context = if let Some(provider) = &provider {
        format!("editor:{provider}")
    } else if let Some(client) = input["clientId"].as_str() {
        if client.len() > 128 || !super::matches(r"^[A-Za-z0-9_-]+$", client) {
            return Err(ApiError::new(400, "Некорректный контекст редактора"));
        }
        // A browser's draft of an editor buffer is owned by that browser,
        // rather than by the editor whose saved link it originally followed.
        format!(
            "web:{client}:{}",
            locator
                .and_then(|value| value["provider"].as_str())
                .unwrap_or_default()
        )
    } else {
        format!("web:{}", uuid::Uuid::new_v4())
    };
    let key = format!(
        "code:{}",
        json!([
            context,
            operation,
            file["path"],
            overlays,
            position,
            environment
        ])
    );
    let documents = overlays
        .into_iter()
        .map(|(path, text)| {
            let uri = file_uri(&path);
            let offsets = crate::syntax::probe_offsets(&text).unwrap_or_default();
            (
                uri,
                Document {
                    text,
                    version: None,
                    probe_offsets: offsets,
                },
            )
        })
        .collect();
    Ok(EditorRequest {
        key,
        operation,
        documents,
        environment,
        context,
        parameters: json!({"textDocument":{"uri":uri},"position":position,"editorProvider":provider}),
    })
}
impl EditorRequest {
    pub fn execute(self, contexts: &mut Contexts) -> ApiResult<Value> {
        let root = contexts.settings.root.clone();
        let explorer = contexts.explorer.clone();
        let context = contexts.editor_context(&self.context)?;
        context.worker.set_environment(self.environment.clone());
        context
            .bridge
            .set_environment(self.environment.unwrap_or_else(|| {
                json!(std::env::vars().collect::<std::collections::BTreeMap<_, _>>())
            }));
        *context.documents.write().unwrap() = self.documents.clone();
        let mut parameters = self.parameters;
        if parameters["editorProvider"].is_null() {
            parameters["editorProvider"] = json!(context.bridge.endpoint);
        }
        // Editor protocol returns an empty result for invalid Lua.
        evaluate_request(
            &mut context.worker,
            &root,
            &self.documents,
            &self.operation,
            &parameters,
            Some(&explorer),
        )
        .map_err(worker_error)
    }
}
