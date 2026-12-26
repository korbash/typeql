pub(crate) mod address;
mod auth;
mod code;
pub mod execution;
mod freshness;
pub use freshness::frontend_is_current;
mod in_flight;
mod owned;
mod query;
pub use query::bind_sql;
mod query_backend;
mod release;
pub use query_backend::{BackendFuture, QueryBackend};
pub mod settings;
pub mod snowflake;
mod start;
#[cfg(test)]
mod tests;
use crate::protocol::Explorer;
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{body::Incoming, service::service_fn, Method, Request, Response};
use hyper_util::rt::TokioIo;
use in_flight::Queue;
use serde_json::{json, Value};
use settings::Settings;
pub(crate) use snowflake::Snowflake;
pub(crate) use start::still_running;
pub use start::{run_client, start, stop, wait_for_stop};
use std::{
    convert::Infallible,
    path::Path,
    sync::{Arc, OnceLock},
};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use typeql_core::read_model::{DisplayRequest, DisplayTarget, ExplorerRequest, SavedOpen};

#[derive(Clone, Debug)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
    /// A stable code the frontend maps to its own explanation.
    pub reason: Option<&'static str>,
}
pub type ApiResult<T> = Result<T, ApiError>;
impl ApiError {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            reason: None,
        }
    }
    pub fn with_reason(self, reason: &'static str) -> Self {
        Self {
            reason: Some(reason),
            ..self
        }
    }
    pub fn internal(error: impl std::fmt::Display) -> Self {
        eprintln!("typeql-web: {error}");
        Self::new(500, "Не удалось обработать запрос")
    }
}
impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}
fn integer_cell(value: i64) -> Value {
    if value.unsigned_abs() <= 9_007_199_254_740_991 { json!(value) } else { json!(value.to_string()) }
}

pub(crate) fn matches(pattern: &'static str, value: &str) -> bool {
    static PATTERNS: OnceLock<
        std::sync::Mutex<std::collections::HashMap<&'static str, regex::Regex>>,
    > = OnceLock::new();
    let mut patterns = PATTERNS.get_or_init(Default::default).lock().unwrap();
    patterns
        .entry(pattern)
        .or_insert_with(|| regex::Regex::new(pattern).expect("valid application regex"))
        .is_match(value)
}
pub(crate) fn decode(value: &str) -> ApiResult<String> {
    let bytes = value.as_bytes();
    let mut output = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let part = bytes
                .get(i + 1..i + 3)
                .and_then(|b| std::str::from_utf8(b).ok())
                .and_then(|s| u8::from_str_radix(s, 16).ok())
                .ok_or_else(|| ApiError::new(400, "Некорректная кодировка URL"))?;
            output.push(part);
            i += 3;
        } else {
            output.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(output).map_err(|_| ApiError::new(400, "Некорректная кодировка URL"))
}
struct App {
    settings: Settings,
    model: Arc<crate::model_builder::ModelBuilder>,
    queue: Queue,
    backend: tokio::sync::Mutex<Arc<dyn QueryBackend>>,
    refresh: tokio::sync::Mutex<()>,
    token: String,
    queries: Arc<tokio::sync::Semaphore>,
    sql_tasks: tokio_util::task::TaskTracker,
    revision: String,
}
impl App {
    fn new(
        settings: Settings,
        backend: Arc<dyn QueryBackend>,
        port: u16,
        token: String,
    ) -> ApiResult<Arc<Self>> {
        if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ApiError::new(500, "Invalid Explorer capability"));
        }
        let explorer = Explorer {
            url: format!("http://localhost:{port}"),
            access_token: Some(token.clone()),
            directory: settings.preview_dir.to_string_lossy().into(),
        };
        let mut contexts = code::Contexts::new(settings.clone(), explorer);
        let model = crate::model_builder::ModelBuilder::shared(
            crate::workspace::Workspace::load(&settings.root).map_err(ApiError::internal)?,
        )
        .map_err(ApiError::internal)?;
        contexts.workspace.attach(model.clone());
        let queue = Queue::new(contexts);
        let revision = freshness::service_revision(&settings).map_err(ApiError::internal)?;
        Ok(Arc::new(Self {
            settings,
            queue,
            model,
            backend: tokio::sync::Mutex::new(backend),
            refresh: tokio::sync::Mutex::new(()),
            token,
            queries: Arc::new(tokio::sync::Semaphore::new(3)),
            sql_tasks: tokio_util::task::TaskTracker::new(),
            revision,
        }))
    }
    fn request_key(&self, key: impl serde::Serialize) -> ApiResult<String> {
        Ok(json!([key, self.model.input_version().map_err(ApiError::internal)?]).to_string())
    }
    async fn explore(&self, request: ExplorerRequest) -> ApiResult<Value> {
        let key = self.request_key(&request)?;
        self.queue
            .run(key, move |contexts| contexts.explore(request))
            .await
    }
    fn databases(&self, backend: &dyn QueryBackend) -> ApiResult<Value> {
        if self.settings.read_sqlite.is_some() {
            return Ok(json!([{"id":"sqlite","name":"SQLite","engine":"sqlite"}]));
        }
        backend.databases()
    }
    async fn refresh_connection(&self) -> ApiResult<()> {
        let _guard = self.refresh.try_lock()
            .map_err(|_| ApiError::new(409, "Подключение уже обновляется"))?;
        let current = self.backend.lock().await.clone();
        if self.settings.read_sqlite.is_some() || !current.can_refresh() {
            return Err(ApiError::new(409, "Обновление подключения недоступно"));
        }
        let limits = self.settings.execution.clone();
        let next = tokio::task::spawn_blocking(move || current.refreshed(&limits))
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| ApiError::new(503, "Не удалось создать клиент Snowflake. Сохранено прежнее подключение."))?;
        *self.backend.lock().await = next;
        Ok(())
    }
}
// JavaScript Number.isInteger accepts JSON numbers written as 3.0 as well.
fn integer(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| {
        value
            .as_f64()
            .filter(|n| n.is_finite() && *n >= 0.0 && *n < u64::MAX as f64 && n.fract() == 0.0)
            .map(|n| n as u64)
    })
}
/// A `namespace.Name` path: the last dot separates the name from its namespace.
fn valid_path(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        s.len() <= 1000 && matches(r"^[^.\x00-\x1f\x7f]+(\.[^.\x00-\x1f\x7f]+)+$", s)
    })
}

fn json_response(status: u16, value: Value) -> Response<Full<Bytes>> {
    response(
        status,
        "application/json; charset=utf-8",
        value.to_string().into_bytes(),
    )
}
fn response(status: u16, mime: &str, body: Vec<u8>) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .header("Content-Type", mime)
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer")
        .header("X-Frame-Options", "DENY")
        .body(Full::new(Bytes::from(body)))
        .unwrap()
}
async fn body(request: Request<Incoming>, limit: usize, byte_limit: usize) -> ApiResult<Value> {
    let bytes = Limited::new(request.into_body(), byte_limit)
        .collect()
        .await
        .map_err(|_| ApiError::new(413, "Слишком большой запрос"))?
        .to_bytes();
    let text =
        std::str::from_utf8(&bytes).map_err(|_| ApiError::new(400, "Ожидается JSON object"))?;
    if text.encode_utf16().count() > limit {
        return Err(ApiError::new(413, "Слишком большой запрос"));
    }
    let value: Value =
        serde_json::from_str(text).map_err(|_| ApiError::new(400, "Ожидается JSON object"))?;
    if !value.is_object() {
        return Err(ApiError::new(400, "Ожидается JSON object"));
    }
    Ok(value)
}
struct CancelOnDrop(CancellationToken);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}
async fn handle(
    app: Arc<App>,
    request: Request<Incoming>,
    connection: CancellationToken,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let cancel = connection.child_token();
    let _guard = CancelOnDrop(cancel.clone());
    let result = tokio::select! {biased;_=cancel.cancelled()=>Err(ApiError::new(499,"Запрос отменён")),result=route(app,request,cancel.clone())=>result};
    let response = match result {
        Ok(response) => response,
        Err(error) => json_response(
            error.status,
            match error.reason {
                Some(reason) => json!({"error":error.message,"reason":reason}),
                None => json!({"error":error.message}),
            },
        ),
    };
    Ok(response)
}
async fn route(
    app: Arc<App>,
    request: Request<Incoming>,
    cancel: CancellationToken,
) -> ApiResult<Response<Full<Bytes>>> {
    let headers = request.headers();
    let host = headers
        .get("host")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    if !matches(r"^(localhost|127\.0\.0\.1)(:\d+)?$", host) {
        return Err(ApiError::new(
            403,
            "Локальный интерфейс доступен только через localhost",
        ));
    }
    let url = reqwest::Url::parse(&format!("http://{host}{}", request.uri()))
        .map_err(ApiError::internal)?;
    let path = url.path();
    let get = request.method() == Method::GET;
    let post = request.method() == Method::POST;
    // URLSearchParams.get in the existing API selects the first value.
    let mut params = std::collections::HashMap::new();
    for (key, value) in url.query_pairs() {
        params
            .entry(key.to_string())
            .or_insert_with(|| value.to_string());
    }
    let param = |name: &str| params.get(name).map(String::as_str);
    let query = |name: &str| param(name).map_or(Value::Null, |s| json!(s));
    if get && path == "/api/health" {
        return Ok(json_response(
            200,
            json!({"service":"typeql-explorer","runtime":"rust","workspace":app.settings.identity(),"revision":app.revision,"pid":std::process::id()}),
        ));
    }
    if path.starts_with("/api/") {
        let Some(supplied) = headers.get("x-typeql-token").filter(|h| !h.is_empty()) else {
            return Err(ApiError::new(
                401,
                "Нет ключа доступа. Откройте Explorer по ссылке из редактора или командой typeql --web-start",
            )
            .with_reason("token_missing"));
        };
        let supplied = supplied.as_bytes();
        if supplied.len() != app.token.len() || !openssl::memcmp::eq(supplied, app.token.as_bytes())
        {
            return Err(ApiError::new(
                403,
                "Ключ устарел — Explorer перезапущен; откройте новую ссылку",
            )
            .with_reason("token_stale"));
        }
    }
    if post {
        if let Some(origin) = headers.get("origin") {
            let origin = origin.to_str().unwrap_or("");
            if origin != format!("http://{host}")
                && origin != "http://localhost:4200"
                && origin != "http://127.0.0.1:4200"
            {
                return Err(ApiError::new(403, "Недопустимый источник запроса"));
            }
        }
        if headers.get("x-typeql-token").and_then(|h| h.to_str().ok()) != Some(&app.token) {
            return Err(ApiError::new(
                403,
                "Обновите страницу перед выполнением запроса",
            ));
        }
        if !headers
            .get("content-type")
            .and_then(|h| h.to_str().ok())
            .is_some_and(|s| s.starts_with("application/json"))
        {
            return Err(ApiError::new(415, "Ожидается JSON"));
        }
    }
    const REQUEST_LIMIT: usize = 65_536;
    // The editor sends the snippet so it can be checked against saved source.
    // JSON can use six bytes to escape a single byte of that source.
    const LSP_BODY_LIMIT: usize = code::MAX_SOURCE_BYTES * 6 + REQUEST_LIMIT;
    let input = if post && path == "/api/code/lsp" {
        body(request, LSP_BODY_LIMIT, LSP_BODY_LIMIT).await?
    } else if post {
        body(request, REQUEST_LIMIT, REQUEST_LIMIT * 4).await?
    } else {
        json!({})
    };
    let result = match (get, post, path) {
        (true, _, "/api/session") => {
            let database = if app.settings.read_sqlite.is_some() {
                json!("sqlite")
            } else if app.settings.snowflake.database.is_empty() {
                Value::Null
            } else {
                json!(app.settings.snowflake.database)
            };
            let refresh = app.settings.read_sqlite.is_none() && app.backend.lock().await.can_refresh();
            json!({"token":app.token,"defaultDatabaseId":database,"maxRows":app.settings.execution.max_rows(),
                "canRefreshConnection":refresh})
        }
        (_, true, "/api/connection/refresh") => {
            if !params.is_empty() || input != json!({}) {
                return Err(ApiError::new(400, "Обновление подключения не принимает параметры"));
            }
            app.refresh_connection().await?;
            json!({"refreshed":true})
        }
        (true, _, "/api/explorer/catalog") => {
            let key = app.request_key("explorer/catalog")?;
            app.queue.run(key, |contexts| {
                contexts.workspace.evaluate_saved(&contexts.settings.root, crate::saved::SavedRequest::ExplorerCatalog)
                    .map_err(code::worker_error)?.wire().map_err(ApiError::internal)
            }).await?
        }
        (true, _, "/api/code/files") => {
            let settings = app.settings.clone();
            tokio::task::spawn_blocking(move || code::list(&settings)).await.map_err(ApiError::internal)??
        }
        (true, _, "/api/code/file") => {
            let settings = app.settings.clone();
            let value = query("path");
            tokio::task::spawn_blocking(move || code::file(&settings, &value))
                .await
                .map_err(ApiError::internal)??
        }
        (_, true, "/api/code/lsp") => {
            let settings = app.settings.clone();
            let editor = tokio::task::spawn_blocking(move || code::prepare(&settings, input))
                .await
                .map_err(ApiError::internal)??;
            let key = app.request_key(&editor.key)?;
            app.queue
                .run(key, move |contexts| editor.execute(contexts))
                .await?
        }
        (_, true, "/api/explorer/open" | "/api/explorer/view") => {
            let selector =
                address::validate(input.get("selector").cloned().unwrap_or_else(|| json!({})))?;
            let options = input
                .get("options")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|error| ApiError::new(422, error.to_string()))?;
            let document_url = input["documentUrl"].as_str().map(str::to_owned);
            let open = |address| {
                ExplorerRequest::Open(SavedOpen {
                    address,
                    document_url,
                    options,
                })
            };
            match selector["path"]
                .as_str()
                .filter(|_| selector.get("saved").is_none())
            {
                // `/m/namespace.Name` reads the Name's current publication.
                Some(path) => {
                    let path = path.to_owned();
                    let key = app.request_key(&input)?;
                    app.queue
                        .run(key, move |contexts| {
                            let address = contexts.current_address(&path)?;
                            contexts.explore(open(address))
                        })
                        .await?
                }
                None => app.explore(open(address::saved(&selector)?)).await?,
            }
        }
        (_, true, "/api/compile" | "/api/execute") => {
            if input.get("filters").is_some() {
                return Err(ApiError::new(
                    400,
                    "Поддерживаются только аргументы функции",
                ));
            }
            let requested = input
                .get("selector")
                .cloned()
                .unwrap_or_else(|| json!({"path":input["name"]}));
            let (selector, target) = if let Some(file) = requested["path"]
                .as_str()
                .filter(|file| file.ends_with(".lua"))
            {
                if requested
                    .as_object()
                    .unwrap()
                    .keys()
                    .any(|key| key != "path" && key != "generation")
                {
                    return Err(ApiError::new(400, "Неоднозначная ссылка"));
                }
                let resolved = code::path(&app.settings.root, &json!(file))?;
                (
                    json!({"path":file}),
                    DisplayTarget::File {
                        path: crate::platform::normalized(&resolved),
                    },
                )
            } else {
                let selector = address::validate(requested)?;
                let target = if let Some(saved) = selector.get("saved") {
                    DisplayTarget::Declaration {
                        declaration: typeql_protocol::protocol::SavedAddress::parse(saved)
                            .map_err(|error| ApiError::new(400, error))?,
                    }
                } else {
                    DisplayTarget::File {
                        path: selector["path"].as_str().unwrap().into(),
                    }
                };
                (selector, target)
            };
            let display = DisplayRequest {
                max_lag: match input.get("max_lag") {
                    Some(value) => Some(integer(value).ok_or_else(|| ApiError::new(400, "Invalid max_lag in seconds"))?),
                    None => None,
                },
                selector: target,
                scope: None,
            };
            // Hold the same client through release pinning, compilation and execution.
            let backend = app.backend.lock().await.clone();
            let mut permit = None;
            let (mut preview, pin) = if path == "/api/execute" && app.settings.read_scope.is_some() {
                permit = Some(app.query_permit()?);
                app.compile_release(display, cancel.clone(), backend.clone()).await?
            } else {
                (app.explore(ExplorerRequest::Compile(display)).await?, None)
            };
            if let Some(version) = preview["version"].as_u64() {
                preview["generation"] = json!(version.to_string());
                preview["title"] = if let Some(saved) = selector.get("saved") {
                    json!(format!("{}.{}", saved["namespace"].as_str().unwrap(), saved["name"].as_str().unwrap()))
                } else { selector["path"].clone() };
                let fields = preview.as_object_mut().unwrap();
                // The saved SQL compiler returns a projection. The wire
                // inspection field belongs to the separate Explorer document.
                fields.remove("inspection");
            }
            if path == "/api/compile" {
                let arguments = if preview["configuration"]["signature"]["kind"] == "function" {
                    preview["configuration"]["arguments"].clone()
                } else {
                    input
                        .get("arguments")
                        .cloned()
                        .unwrap_or_else(|| selector["arguments"].clone())
                };
                let mut current = selector.clone();
                if !arguments.is_null() {
                    current["arguments"] = arguments;
                }
                let mut response = preview;
                response["url"] = json!(address::object(&current)?);
                response["selector"] = current;
                response
            } else {
                if input["generation"] != preview["generation"] {
                    return Err(ApiError::new(
                        409,
                        "Модель изменилась. Скомпилируйте запрос заново перед выполнением.",
                    ));
                }
                let available = app.databases(backend.as_ref())?;
                let available = available.as_array().unwrap();
                let database = input["database"].as_str().or_else(|| {
                    if app.settings.read_sqlite.is_none() && !app.settings.snowflake.database.is_empty() {
                        Some(app.settings.snowflake.database.as_str())
                    } else if available.len() == 1 {
                        available[0]["id"].as_str()
                    } else {
                        None
                    }
                });
                let database = database
                    .filter(|id| available.iter().any(|d| d["id"] == *id))
                    .ok_or_else(|| ApiError::new(400, "Выберите доступную Snowflake-базу"))?
                    .to_owned();
                let max_rows = app.settings.execution.max_rows();
                let limit = if input["limit"].is_null() {
                    max_rows.min(500)
                } else {
                    integer(&input["limit"])
                        .filter(|n| (1..=max_rows as u64).contains(n))
                        .ok_or_else(|| {
                            ApiError::new(
                                400,
                                format!("Лимит должен быть от 1 до {max_rows} строк"),
                            )
                        })? as usize
                };
                if !input["parameters"].is_object() {
                    return Err(ApiError::new(400, "Ожидаются значения параметров"));
                }
                let permit = match permit {
                    Some(permit) => permit,
                    None => app.query_permit()?,
                };
                let parameters = input["parameters"].clone();
                // Detached cleanup survives the HTTP future being dropped. The
                // connection token interrupts SQL and sends bounded cancellation.
                app.sql_tasks
                    .spawn(async move {
                        let _permit = permit;
                        if let Some(pin) = pin {
                            return pin.execute(backend, database, preview, parameters, limit, cancel).await;
                        }
                        backend
                            .execute(database, preview, parameters, limit, cancel)
                            .await
                    })
                    .await
                    .map_err(ApiError::internal)??
            }
        }
        _ => {
            if path.starts_with("/api/") {
                return Err(ApiError::new(404, "API route не найден"));
            }
            if get && path == "/favicon.ico" {
                return Ok(response(204, "application/octet-stream", Vec::new()));
            }
            if !get {
                return Err(ApiError::new(405, "Метод не поддерживается"));
            }
            let path = if path == "/"
                || path == "/code"
                || matches(r"^/q/[a-f0-9]{64}$", path)
                || matches(r"^/(m|e|c)/[^/]+$", path)
                || matches(r"^/metric/[^/]+/[^/]+(/[^/]+)?$", path)
            {
                "/index.html".into()
            } else {
                decode(path)?
            };
            let file = settings::resolve(&app.settings.static_dir, format!(".{path}"));
            if !file.starts_with(&app.settings.static_dir) || file == app.settings.static_dir {
                return Err(ApiError::new(403, "Недопустимый путь"));
            }
            let bytes = tokio::fs::read(&file).await.map_err(|_| {
                ApiError::new(404, "Интерфейс не собран. Выполните npm run build в web/.")
            })?;
            let mime = match file.extension().and_then(|s| s.to_str()) {
                Some("html") => "text/html",
                Some("js") => "text/javascript",
                Some("css") => "text/css",
                Some("svg") => "image/svg+xml",
                Some("woff2") => "font/woff2",
                _ => "application/octet-stream",
            };
            return Ok(response(200, &format!("{mime}; charset=utf-8"), bytes));
        }
    };
    let contract = match path {
        "/api/compile" => Some("Preview"),
        "/api/execute" => Some("Result"),
        "/api/session" => Some("ApiSession"),
        _ => None,
    };
    if let Some(contract) = contract {
        typeql_protocol::contract::validate(contract, &result).map_err(ApiError::internal)?;
    }
    Ok(json_response(200, result))
}
#[cfg(test)]
async fn serve(
    listener: TcpListener,
    settings: Settings,
    backend: Arc<dyn QueryBackend>,
    shutdown: CancellationToken,
    access_token: String,
) -> ApiResult<()> {
    serve_owned(listener, settings, backend, shutdown, None, access_token).await
}
pub(crate) async fn serve_owned(
    listener: TcpListener,
    settings: Settings,
    backend: Arc<dyn QueryBackend>,
    shutdown: CancellationToken,
    ready: Option<std::sync::mpsc::Sender<Result<(), String>>>,
    access_token: String,
) -> ApiResult<()> {
    let port = listener.local_addr().map_err(ApiError::internal)?.port();
    let app = match App::new(settings, backend, port, access_token) {
        Ok(app) => app,
        Err(error) => {
            if let Some(ready) = ready {
                let _ = ready.send(Err(error.message.clone()));
            }
            return Err(error);
        }
    };
    if let Some(ready) = ready {
        let _ = ready.send(Ok(()));
    }
    let connections = CancellationToken::new();
    loop {
        let (socket, _) = tokio::select! {_ = shutdown.cancelled()=>break,result=listener.accept()=>result.map_err(ApiError::internal)?};
        let app = app.clone();
        let connection = connections.child_token();
        tokio::spawn(async move {
            let _guard = CancelOnDrop(connection.clone());
            let cancel = connection.clone();
            let service = service_fn(move |request| handle(app.clone(), request, cancel.clone()));
            let serving = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(socket), service);
            tokio::select! {_ = connection.cancelled()=>{},result=serving=>{if let Err(error)=result {if !error.is_incomplete_message(){eprintln!("typeql-web: connection: {error}");}}}}
        });
    }
    connections.cancel();
    app.queue.close().await;
    app.sql_tasks.close();
    app.sql_tasks.wait().await;
    Ok(())
}
pub fn run(root: &Path) -> Result<i32, String> {
    let explorer = start(root)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        #[cfg(unix)]
        {
            let mut term =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    .map_err(|e| e.to_string())?;
            let mut interrupt =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
                    .map_err(|e| e.to_string())?;
            eprintln!("TypeQL Explorer: {}", explorer.browser_url());
            tokio::select! {_=term.recv()=>{},_=interrupt.recv()=>{}}
        }
        #[cfg(not(unix))]
        {
            eprintln!("TypeQL Explorer: {}", explorer.browser_url());
            tokio::signal::ctrl_c().await.map_err(|e| e.to_string())?;
        }
        Ok::<(), String>(())
    })?;
    Ok(0)
}
