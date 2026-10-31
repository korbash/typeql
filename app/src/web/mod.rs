mod address;
mod auth;
mod code;
mod freshness;
pub use freshness::frontend_is_current;
mod in_flight;
pub(crate) mod owned;
mod query;
pub use query::bind_sql;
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
use snowflake::{QueryBackend, Snowflake};
pub use start::start;
use std::{
    convert::Infallible,
    path::Path,
    sync::{Arc, OnceLock},
};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
}
pub type ApiResult<T> = Result<T, ApiError>;
impl ApiError {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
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
    reader: code::SnapshotReader,
    settings: Settings,
    queue: Queue,
    backend: Arc<dyn QueryBackend>,
    databases: OnceLock<Value>,
    token: String,
    queries: Arc<tokio::sync::Semaphore>,
    sql_tasks: tokio_util::task::TaskTracker,
    revision: String,
    shutdown: CancellationToken,
    activity: Option<Arc<owned::Activity>>,
}
impl App {
    fn new(
        settings: Settings,
        backend: Arc<dyn QueryBackend>,
        port: u16,
        shutdown: CancellationToken,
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
        let contexts = code::Contexts::new(settings.clone(), explorer);
        let reader = contexts.reader.clone();
        let queue = Queue::new(contexts);
        let revision = freshness::service_revision(&settings).map_err(ApiError::internal)?;
        Ok(Arc::new(Self {
            reader,
            settings,
            queue,
            backend,
            databases: OnceLock::new(),
            token,
            queries: Arc::new(tokio::sync::Semaphore::new(3)),
            sql_tasks: tokio_util::task::TaskTracker::new(),
            revision,
            shutdown,
            activity: None,
        }))
    }
    async fn explore(&self, args: Vec<String>) -> ApiResult<Value> {
        let key = format!("workspace:{}", json!(args));
        let reader = self.reader.read().unwrap().clone();
        if let Some((host, pool)) = reader {
            let arguments = args.clone();
            let packet = tokio::task::spawn_blocking(move || {
                host.read_model(pool, json!({"kind":"explorer","args":arguments}))
            })
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?
            .map_err(ApiError::internal)?;
            if !packet.is_null() {
                if packet["freshness"]["state"] == "stale" {
                    let queue = self.queue.clone();
                    let arguments = args.clone();
                    let refresh_key = key.clone();
                    tokio::spawn(async move {
                        let _ = queue
                            .run(refresh_key, move |contexts| {
                                contexts.explore(arguments, None)
                            })
                            .await;
                    });
                }
                return Ok(response_freshness(
                    address::decorate(packet["result"].clone(), None),
                    packet["freshness"].clone(),
                ));
            }
        }
        let result = self
            .queue
            .run(key, move |contexts| contexts.explore(args, None))
            .await?;
        Ok(evaluated_response(result))
    }
    fn databases(&self) -> ApiResult<Value> {
        if let Some(value) = self.databases.get() {
            return Ok(value.clone());
        }
        let value = self.backend.databases()?;
        let _ = self.databases.set(value.clone());
        Ok(value)
    }
    async fn lua(&self, args: &[&str]) -> ApiResult<Value> {
        self.explore(args.iter().map(|s| s.to_string()).collect())
            .await
    }
    async fn packet_context(
        &self,
        operation: &str,
        value: Value,
        locator: Option<Value>,
    ) -> ApiResult<Value> {
        let args = vec![operation.to_owned(), value.to_string()];
        if locator.is_none() {
            return self.explore(args).await;
        }
        let key = format!("current:{}", json!([args, locator]));
        let context = locator
            .as_ref()
            .and_then(|locator| locator["provider"].as_str())
            .map(|provider| format!("editor:{provider}"))
            .unwrap_or_else(|| "disk".into());
        let result = self
            .queue
            .run_context(context, key, move |contexts| {
                contexts.explore(args, locator.as_ref())
            })
            .await?;
        Ok(evaluated_response(result))
    }
}
tokio::task_local! {
    // Scoped to one HTTP request, including when it moves between executor
    // threads. Array APIs retain their shape and carry metadata in a header.
    static RESPONSE_FRESHNESS: std::cell::RefCell<Option<Value>>;
}
fn response_freshness(mut result: Value, freshness: Value) -> Value {
    let _ = RESPONSE_FRESHNESS.try_with(|slot| *slot.borrow_mut() = Some(freshness.clone()));
    if let Some(object) = result.as_object_mut() {
        object.insert("freshness".into(), freshness);
    }
    result
}
fn evaluated_response(result: Value) -> Value {
    let freshness = result
        .get("freshness")
        .cloned()
        .unwrap_or_else(|| json!({"state":"current","source":"evaluation"}));
    response_freshness(result, freshness)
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
fn valid_path(value: &Value) -> bool {
    value.as_str().is_some_and(|s|s.len()<=1000&&matches(r"^(queries|dimensions|metrics|base|tables|types|namespaces)\.[A-Za-z_][A-Za-z0-9_]*(\.[A-Za-z_][A-Za-z0-9_]*)*$",s))
}
fn copy(packet: &mut Value, input: &Value, keys: &[&str]) {
    for key in keys {
        if let Some(value) = input.get(*key) {
            packet[*key] = value.clone();
        }
    }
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
async fn body(request: Request<Incoming>, limit: usize) -> ApiResult<Value> {
    let bytes = Limited::new(request.into_body(), limit * 4)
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
    let _activity = app.activity.as_ref().map(|activity| activity.enter());
    let cancel = connection.child_token();
    let _guard = CancelOnDrop(cancel.clone());
    let (result,freshness)=RESPONSE_FRESHNESS.scope(std::cell::RefCell::new(None),async {
        let result = tokio::select! {biased;_ = cancel.cancelled()=>Err(ApiError::new(499,"Запрос отменён")),result=route(app,request,cancel.clone())=>result};
        (result,RESPONSE_FRESHNESS.with(|slot|slot.borrow().clone()))
    }).await;
    let mut response = match result {
        Ok(response) => response,
        Err(error) => json_response(error.status, json!({"error":error.message})),
    };
    if let Some(freshness) = freshness {
        if let Ok(value) = hyper::header::HeaderValue::from_str(&freshness.to_string()) {
            response.headers_mut().insert("X-TypeQL-Freshness", value);
        }
    }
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
        let supplied = headers
            .get("x-typeql-token")
            .and_then(|h| h.to_str().ok())
            .unwrap_or_default();
        if supplied.len() != app.token.len()
            || !openssl::memcmp::eq(supplied.as_bytes(), app.token.as_bytes())
        {
            return Err(ApiError::new(
                403,
                "Откройте Explorer по ссылке из редактора или typeql --web-start",
            ));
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
    let input = if post {
        body(
            request,
            if path == "/api/code/lsp" {
                1200000
            } else {
                65536
            },
        )
        .await?
    } else {
        json!({})
    };
    let result = match (get, post, path) {
        (_, true, "/api/service/stop") => {
            if input["workspace"] != app.settings.identity()
                || input["revision"] != app.revision
                || input["pid"] != std::process::id()
            {
                return Err(ApiError::new(409, "Состояние сервиса изменилось"));
            }
            let stop = app.shutdown.clone();
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                stop.cancel();
            });
            return Ok(json_response(202, json!({"stopping":true})));
        }
        (true, _, "/api/session") => {
            json!({"token":app.token,"defaultDatabaseId":if app.settings.snowflake.database.is_empty(){Value::Null}else{json!(app.settings.snowflake.database)}})
        }
        (true, _, "/api/code/files") => code::list(&app.settings)?,
        (true, _, "/api/code/file") => {
            let context = if let Some(hex) = param("context") {
                if hex.len() > 12000 || !matches(r"^(?:[a-f0-9]{2})+$", hex) {
                    return Err(ApiError::new(400, "Некорректный контекст редактора"));
                }
                let bytes = (0..hex.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&hex[i..i + 2], 16))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(ApiError::internal)?;
                Some(
                    serde_json::from_slice::<Value>(&bytes)
                        .map_err(|_| ApiError::new(400, "Некорректный контекст редактора"))?,
                )
            } else {
                None
            };
            let settings = app.settings.clone();
            let value = query("path");
            tokio::task::spawn_blocking(move || code::file(&settings, &value, context.as_ref()))
                .await
                .map_err(ApiError::internal)??
        }
        (_, true, "/api/code/lsp") => {
            let settings = app.settings.clone();
            let editor = tokio::task::spawn_blocking(move || code::prepare(&settings, input))
                .await
                .map_err(ApiError::internal)??;
            app.queue
                .run_context(
                    editor.context.clone(),
                    editor.key.clone(),
                    move |contexts| editor.execute(contexts),
                )
                .await?
        }
        (true, _, "/api/databases") => app.databases()?,
        (true, _, "/api/catalog") => app.lua(&["--catalog"]).await?,
        (true, _, "/api/namespaces") => app.lua(&["--namespaces"]).await?,
        (true, _, "/api/graph") => app.lua(&["--graph"]).await?,
        (true, _, "/api/inspect") => {
            if !valid_path(&query("path")) {
                return Err(ApiError::new(400, "Некорректный путь модели или метрики"));
            }
            let dimension = param("dimension").unwrap_or("");
            let component = param("component").unwrap_or("");
            if !dimension.is_empty() && dimension != "result" && dimension != "domain" {
                return Err(ApiError::new(400, "Некорректная размерность"));
            }
            if !component.is_empty()
                && (component.len() > 128 || !matches(r"^[1-9]\d*(\.[1-9]\d*)*$", component))
            {
                return Err(ApiError::new(400, "Некорректный компонент множества"));
            }
            app.lua(&[param("path").unwrap(), "--inspect", dimension, component])
                .await?
        }
        (true, _, "/api/explorer/resource") => {
            let mut packet = json!({"method":"resource","knownVersion":query("version"),"knownNavigation":query("navigation")});
            if let Some(order) = param("order").filter(|s| !s.is_empty()) {
                packet["order"] = serde_json::from_str(order).map_err(ApiError::internal)?;
            }
            app.packet_context(
                "--explorer",
                packet,
                param("provider")
                    .filter(|p| !p.is_empty())
                    .map(|provider| json!({"provider":provider})),
            )
            .await?
        }
        (_, true, "/api/explorer/navigation") => {
            app.packet_context(
                "--explorer",
                json!({"method":"navigation","order":input.get("order").unwrap_or(&json!([]))}),
                input["provider"]
                    .as_str()
                    .map(|provider| json!({"provider":provider})),
            )
            .await?
        }
        (_, true, "/api/explorer/open" | "/api/explorer/view") => {
            let selector =
                address::validate(input.get("selector").cloned().unwrap_or_else(|| json!({})))?;
            let locator = address::locator_context(&selector);
            let mut base = selector.clone();
            for key in [
                "provider",
                "reference",
                "member",
                "dimension",
                "component",
                "generation",
            ] {
                base.as_object_mut().unwrap().remove(key);
            }
            let object_url = if selector["locator"].is_object() || !selector["arguments"].is_null()
            {
                address::object(&base)?
            } else {
                String::new()
            };
            let mut packet = json!({"method":"open","selector":selector,"objectUrl":object_url});
            copy(
                &mut packet,
                &input,
                &[
                    "documentUrl",
                    "options",
                    "knownVersion",
                    "knownNavigation",
                    "compact",
                ],
            );
            if selector["dimension"].as_str().is_none_or(str::is_empty)
                && selector["component"].as_str().is_none_or(str::is_empty)
            {
                copy(&mut packet, &selector, &["reference"]);
            }
            app.packet_context("--explorer", packet, locator).await?
        }
        (_, true, "/api/compile" | "/api/execute") => {
            if input.get("filters").is_some() {
                return Err(ApiError::new(
                    400,
                    "Поддерживаются только аргументы функции",
                ));
            }
            let selector = address::validate(
                input
                    .get("selector")
                    .cloned()
                    .unwrap_or_else(|| json!({"path":input["name"]})),
            )?;
            let mut packet = json!({"selector":selector});
            copy(&mut packet, &input, &["arguments"]);
            let preview = app
                .packet_context("--compile", packet, address::locator_context(&selector))
                .await?;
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
                let available = app.databases()?;
                let available = available.as_array().unwrap();
                let database = input["database"].as_str().or_else(|| {
                    if !app.settings.snowflake.database.is_empty() {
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
                let limit = if input["limit"].is_null() {
                    500
                } else {
                    integer(&input["limit"])
                        .filter(|n| (1..=2000).contains(n))
                        .ok_or_else(|| ApiError::new(400, "Лимит должен быть от 1 до 2000 строк"))?
                        as usize
                };
                if !input["parameters"].is_object() {
                    return Err(ApiError::new(400, "Ожидаются значения параметров"));
                }
                let permit = app.queries.clone().try_acquire_owned().map_err(|_| {
                    ApiError::new(429, "Уже выполняются три запроса. Дождитесь результата.")
                })?;
                let backend = app.backend.clone();
                let parameters = input["parameters"].clone();
                // Detached cleanup survives the HTTP future being dropped. The
                // connection token interrupts SQL and sends bounded cancellation.
                app.sql_tasks
                    .spawn(async move {
                        let _permit = permit;
                        backend
                            .execute(database, preview, parameters, limit, cancel)
                            .await
                    })
                    .await
                    .map_err(ApiError::internal)??
            }
        }
        _ => {
            if path.starts_with("/api/previews/") {
                return Err(ApiError::new(410,"Сохранённые ссылки больше не поддерживаются. Откройте актуальную модель из каталога или создайте ссылку в редакторе."));
            }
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
                || matches(r"^/(m|e)/[^/]+$", path)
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
        "/api/catalog" => Some("Catalog"),
        "/api/databases" => Some("Databases"),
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
/// Used by the production binary and by the development-only browser fixture.
pub async fn serve(
    listener: TcpListener,
    settings: Settings,
    backend: Arc<dyn QueryBackend>,
    shutdown: CancellationToken,
    access_token: String,
) -> ApiResult<()> {
    serve_owned(
        listener,
        settings,
        backend,
        shutdown,
        None,
        None,
        access_token,
    )
    .await
}
pub(crate) async fn serve_owned(
    listener: TcpListener,
    settings: Settings,
    backend: Arc<dyn QueryBackend>,
    shutdown: CancellationToken,
    activity: Option<Arc<owned::Activity>>,
    ready: Option<std::sync::mpsc::Sender<Result<(), String>>>,
    access_token: String,
) -> ApiResult<()> {
    let port = listener.local_addr().map_err(ApiError::internal)?.port();
    let mut app = match App::new(settings, backend, port, shutdown.clone(), access_token) {
        Ok(app) => app,
        Err(error) => {
            if let Some(ready) = ready {
                let _ = ready.send(Err(error.message.clone()));
            }
            return Err(error);
        }
    };
    Arc::get_mut(&mut app).unwrap().activity = activity;
    if let Some(ready) = ready {
        let _ = ready.send(Ok(()));
    }
    let warm = app.clone();
    tokio::spawn(async move {
        let _activity = warm.activity.as_ref().map(|activity| activity.enter());
        let started = std::time::Instant::now();
        match warm.lua(&["--warmup"]).await {
            Ok(_) => eprintln!(
                "typeql-web: warmup ready {}ms",
                started.elapsed().as_millis()
            ),
            Err(error) => eprintln!("typeql-web: warmup failed: {error}"),
        }
    });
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
    let workspace = crate::workspace::Workspace::load(root)?;
    let client = crate::workspace_owner::Client::connect(&workspace)?;
    let explorer: Explorer =
        serde_json::from_value(client.call("explorer", Value::Null)?).map_err(|e| e.to_string())?;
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
    drop(client);
    Ok(0)
}
