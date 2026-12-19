use super::*;
mod refresh;
const ACCESS: &str = "1111111111111111111111111111111111111111111111111111111111111111";
fn client_builder() -> reqwest::ClientBuilder {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("x-typeql-token", ACCESS.parse().unwrap());
    reqwest::Client::builder().default_headers(headers)
}
use std::{fs, path::PathBuf, time::Duration};
struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("typeql-http-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("HTTP fixture retained at {}", self.0.display());
            return;
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}
struct Fixture;
impl QueryBackend for Fixture {
    fn databases(&self) -> ApiResult<Value> {
        Ok(json!([{"id":"FIXTURE_DB","name":"Test warehouse","engine":"snowflake"}]))
    }
    fn execute<'a>(
        &'a self,
        database: String,
        preview: Value,
        _parameters: Value,
        _limit: usize,
        _cancel: CancellationToken,
    ) -> BackendFuture<'a> {
        Box::pin(async move {
            Ok(
                json!({"columns":[],"rows":[],"rowCount":0,"truncated":false,"database":database,"elapsedMs":1,"executedSql":preview["sql"]}),
            )
        })
    }
}

struct BrowserQueryBackend;

impl QueryBackend for BrowserQueryBackend {
    fn databases(&self) -> ApiResult<Value> {
        Fixture.databases()
    }

    fn execute<'a>(
        &'a self,
        _database: String,
        mut preview: Value,
        parameters: Value,
        limit: usize,
        cancel: CancellationToken,
    ) -> BackendFuture<'a> {
        Box::pin(async move {
            // The browser fixture uses expressions shared by both dialects.
            // Run the generated statement unchanged through the real SQLite reader.
            let db = rusqlite::Connection::open_in_memory().map_err(ApiError::internal)?;
            preview["dialect"] = json!("sqlite");
            release::sqlite::execute(db, preview, parameters, limit, cancel).await
        })
    }
}

#[tokio::test]
async fn sqlite_preserves_exact_cells_and_only_marks_consistently_numeric_columns() {
    let sql = "SELECT 9007199254740991 AS id, NULL AS amount, 1 AS mixed
               UNION ALL SELECT 9007199254740992, 1, 'x'
               UNION ALL SELECT 9007199254740993, 0.25, 2
               UNION ALL SELECT -9007199254740993, 0, NULL
               UNION ALL SELECT 'outside', 'outside', 'outside'";
    let result = release::sqlite::execute(
        rusqlite::Connection::open_in_memory().unwrap(),
        json!({"dialect":"sqlite", "sql":sql, "parameters":[]}), json!({}), 4, CancellationToken::new()
    ).await.unwrap();
    assert_eq!(result["truncated"], true);
    assert_eq!(result["columns"][0]["type"], "type/Integer");
    assert_eq!(result["columns"][1]["type"], "type/Float");
    assert_eq!(result["columns"][2]["type"], "type/*");
    assert_eq!(result["rows"][0][0], 9007199254740991_i64);
    assert_eq!(result["rows"][1][0], "9007199254740992");
    assert_eq!(result["rows"][2][0], "9007199254740993");
    assert_eq!(result["rows"][3][0], "-9007199254740993");
}

#[tokio::test]
#[ignore = "server process launched and stopped by the Playwright SDK query test"]
async fn browser_saved_query_server() {
    use std::io::Read;

    let root = PathBuf::from(std::env::var_os("TYPEQL_BROWSER_QUERY_ROOT").unwrap());
    let workspace = crate::workspace::Workspace::load(&root).unwrap();
    let model = crate::model_builder::ModelBuilder::owned(workspace).unwrap();
    model.register_owner();
    let settings = Settings::with_environment(&root, Default::default()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let shutdown = CancellationToken::new();
    let stop = shutdown.clone();
    let server = tokio::spawn(async move {
        serve(
            listener,
            settings,
            Arc::new(BrowserQueryBackend),
            stop,
            ACCESS.into(),
        )
        .await
    });
    println!(
        "TYPEQL_BROWSER_QUERY {}",
        json!({
            "url": format!("http://{address}"), "token": ACCESS
        })
    );
    tokio::task::spawn_blocking(|| std::io::stdin().read_to_end(&mut Vec::new()))
        .await
        .unwrap()
        .unwrap();
    shutdown.cancel();
    server.await.unwrap().unwrap();
    model.shutdown();
}
async fn get(client: &reqwest::Client, base: &str, path: &str) -> Value {
    let response = client.get(format!("{base}{path}")).send().await.unwrap();
    let status = response.status();
    let value = response.json().await.unwrap();
    assert_eq!(status, 200, "{path}: {value}");
    value
}
async fn post(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    path: &str,
    value: Value,
) -> reqwest::Response {
    client
        .post(format!("{base}{path}"))
        .header("X-TypeQL-Token", token)
        .json(&value)
        .send()
        .await
        .unwrap()
}

const HTTP_MODEL: &str = r#"
local ns=tq.namespace('core')
ns.Item=tq.dimension()
local Item=ns.Item:with_namespace(ns)
Item:declare('id',tq.Number,{inverse=true})
Item:declare('field',tq.String)
tq.use(ns)
local dwh=tq.namespace('dwh')
local t=ns.Item:materialized_as{database='main',table='items'}
t.id=t.id;t.field=t.field
dwh.ITEMS=t
ns.Item:require_storage()
local observed=ns.Item.field
return ns.Item
"#;

struct PendingBackend {
    began: tokio::sync::mpsc::Sender<()>,
    cancelled: tokio::sync::mpsc::Sender<()>,
}
impl QueryBackend for PendingBackend {
    fn databases(&self) -> ApiResult<Value> {
        Fixture.databases()
    }
    fn execute<'a>(
        &'a self,
        _database: String,
        _preview: Value,
        _parameters: Value,
        _limit: usize,
        cancel: CancellationToken,
    ) -> BackendFuture<'a> {
        Box::pin(async move {
            self.began.send(()).await.unwrap();
            cancel.cancelled().await;
            self.cancelled.send(()).await.unwrap();
            Err(ApiError::new(499, "Запрос отменён"))
        })
    }
}
#[tokio::test]
async fn http_disconnect_cancels_sql_and_releases_query_limit() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let directory = Directory::new();
    fs::write(directory.0.join("model.lua"), HTTP_MODEL).unwrap();
    fs::write(
        directory.0.join("typeql.json"),
        json!({"library":repository}).to_string(),
    )
    .unwrap();
    let model = crate::model_builder::ModelBuilder::owned(
        crate::workspace::Workspace::load(&directory.0).unwrap(),
    )
    .unwrap();
    model.register_owner();
    let selector = json!({"path":"model.lua"});
    let settings = Settings::with_environment(
        &directory.0,
        std::collections::HashMap::from([("SNOWFLAKE_MAX_ROWS".into(), "10".into())]),
    )
    .unwrap();
    let (began, mut started) = tokio::sync::mpsc::channel(3);
    let (cancelled, mut cancelled_rx) = tokio::sync::mpsc::channel(3);
    let backend = Arc::new(PendingBackend { began, cancelled });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let shutdown = CancellationToken::new();
    let stop = shutdown.clone();
    let server =
        tokio::spawn(async move { serve(listener, settings, backend, stop, ACCESS.into()).await });
    let client = client_builder().build().unwrap();
    let session = get(&client, &base, "/api/session").await;
    assert_eq!(session["maxRows"], 10);
    let token = session["token"].as_str().unwrap().to_owned();
    let compiled: Value = post(
        &client,
        &base,
        &token,
        "/api/compile",
        json!({"selector":selector}),
    )
    .await
    .json()
    .await
    .unwrap();
    assert!(compiled["generation"].is_string(), "{compiled}");
    assert!(
        compiled["sql"]
            .as_str()
            .unwrap()
            .contains("\"main\".\"items\""),
        "{compiled}"
    );
    let repeated: Value = post(
        &client,
        &base,
        &token,
        "/api/compile",
        json!({"selector":selector}),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(
        compiled["generation"], repeated["generation"],
        "unchanged preview inputs must retain their generation"
    );
    let payload = json!({"selector":selector,"generation":compiled["generation"],"database":"FIXTURE_DB","parameters":{}});
    let mut stale = payload.clone();
    stale["generation"] = json!("stale");
    assert_eq!(
        post(&client, &base, &token, "/api/execute", stale)
            .await
            .status(),
        409,
    );
    let mut excessive = payload.clone();
    excessive["limit"] = json!(11);
    let response = post(&client, &base, &token, "/api/execute", excessive).await;
    assert_eq!(response.status(), 400);
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"error": "Лимит должен быть от 1 до 10 строк"})
    );
    let path = "/api/execute".to_owned();
    let mut requests = Vec::new();
    for _ in 0..3 {
        let c = client.clone();
        let base = base.clone();
        let token = token.clone();
        let path = path.clone();
        let payload = payload.clone();
        requests.push(tokio::spawn(async move {
            post(&c, &base, &token, &path, payload.clone()).await
        }));
        tokio::time::timeout(Duration::from_secs(30), started.recv())
            .await
            .expect("query reached backend")
            .unwrap();
    }
    assert_eq!(
        post(&client, &base, &token, &path, payload.clone())
            .await
            .status(),
        429
    );
    requests.pop().unwrap().abort();
    tokio::time::timeout(Duration::from_secs(2), cancelled_rx.recv())
        .await
        .expect("disconnect cancellation")
        .unwrap();
    let c = client.clone();
    let b = base.clone();
    let t = token.clone();
    let p = path.clone();
    let payload = payload.clone();
    let replacement = tokio::spawn(async move { post(&c, &b, &t, &p, payload.clone()).await });
    // Cancellation itself is checked above with a two-second deadline.
    // This wait also includes compiling in a fresh disk-backed semantic owner.
    tokio::time::timeout(Duration::from_secs(30), started.recv())
        .await
        .expect("query slot release")
        .unwrap();
    replacement.abort();
    for request in requests {
        request.abort();
    }
    shutdown.cancel();
    server.await.unwrap().unwrap();
}

// Optional externally owned HTTP regression suite; ordinary SDK tests need no consumer.
include!(concat!(env!("OUT_DIR"), "/consumer_contract.rs"));

#[tokio::test]
async fn http_request_after_recorded_save_does_not_share_older_work() {
    let directory = Directory::new();
    let root = &directory.0;
    let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    fs::write(
        root.join("typeql.json"),
        json!({"library":sdk}).to_string(),
    )
    .unwrap();
    let path = root.join("project.lua");
    fs::write(
        &path,
        "tq.namespace('fixture');return true",
    )
    .unwrap();
    let settings = Settings::with_environment(root, Default::default()).unwrap();
    let model =
        crate::model_builder::ModelBuilder::owned(crate::workspace::Workspace::load(root).unwrap())
            .unwrap();
    model.register_owner();
    let app = App::new(settings, Arc::new(Fixture), 4310, ACCESS.into()).unwrap();
    let before = model.report().unwrap();
    let old_key = app.request_key("same expression").unwrap();
    let (began, mut started) = tokio::sync::mpsc::channel(1);
    let (release, gate) = std::sync::mpsc::channel();
    let first_app = app.clone();
    let first = tokio::spawn(async move {
        first_app
            .queue
            .run(old_key, move |_| {
                began.blocking_send(()).unwrap();
                gate.recv().unwrap();
                Ok(json!("old"))
            })
            .await
    });
    started.recv().await.unwrap();
    fs::write(
        &path,
        "tq.namespace('fixture').changed=tq.Number;return true",
    )
    .unwrap();
    model.did_save(&path).unwrap();
    let new_key = app.request_key("same expression").unwrap();
    let mut second = Box::pin(app.queue.run(new_key, |_| Ok(json!("new"))));
    tokio::select! {biased; result=&mut second=>panic!("queued request completed before release: {result:?}"), _=async{}=>{}}
    release.send(()).unwrap();
    assert_eq!(first.await.unwrap().unwrap(), json!("old"));
    assert_eq!(
        second.await.unwrap(),
        json!("new"),
        "a save must separate in-flight HTTP requests"
    );
    let after = model.report().unwrap();
    assert_eq!(after["parse_work"], before["parse_work"]);
    assert_eq!(after["builds"], 0);
    assert!(!after["pending"].as_object().unwrap().is_empty());
    app.queue.close().await;
    model.shutdown();
}

#[tokio::test]
async fn missing_and_stale_access_keys_are_told_apart() {
    let directory = Directory::new();
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    fs::write(
        directory.0.join("typeql.json"),
        json!({"library":repository}).to_string(),
    )
    .unwrap();
    let model = crate::model_builder::ModelBuilder::owned(
        crate::workspace::Workspace::load(&directory.0).unwrap(),
    )
    .unwrap();
    model.register_owner();
    let settings = Settings::with_environment(&directory.0, Default::default()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let shutdown = CancellationToken::new();
    let stop = shutdown.clone();
    let server = tokio::spawn(async move {
        serve(listener, settings, Arc::new(Fixture), stop, ACCESS.into()).await
    });
    let client = reqwest::Client::new();
    let stale = "2".repeat(64);
    for (token, status, reason) in [
        (None, 401, "token_missing"),
        (Some(""), 401, "token_missing"),
        (Some(stale.as_str()), 403, "token_stale"),
        (Some("short"), 403, "token_stale"),
    ] {
        let mut request = client.get(format!("{base}/api/session"));
        if let Some(token) = token {
            request = request.header("x-typeql-token", token);
        }
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), status, "{token:?}");
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["reason"], reason, "{token:?}: {body}");
    }
    let session = client
        .get(format!("{base}/api/session"))
        .header("x-typeql-token", ACCESS)
        .send()
        .await
        .unwrap();
    assert_eq!(session.status(), 200);
    shutdown.cancel();
    server.await.unwrap().unwrap();
    model.shutdown();
}

#[tokio::test]
async fn a_namespace_path_opens_the_current_publication_of_the_name() {
    let directory = Directory::new();
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    fs::write(
        directory.0.join("model.lua"),
        "local ns=tq.namespace('deals')\nns.Deal=tq.dimension()\nns.Deal:with_namespace(ns):declare('amount',tq.Number)\nreturn true\n",
    )
    .unwrap();
    fs::write(
        directory.0.join("typeql.json"),
        json!({"library":repository}).to_string(),
    )
    .unwrap();
    let model = crate::model_builder::ModelBuilder::owned(
        crate::workspace::Workspace::load(&directory.0).unwrap(),
    )
    .unwrap();
    model.register_owner();
    let crate::saved::SavedReply::Inspection(candidates) = model
        .execute_saved(
            crate::saved::SavedRequest::Inspect(
                typeql_core::read_model::InspectTarget::Namespace {
                    namespace: "deals".into(),
                    name: None,
                },
            ),
            || false,
        )
        .unwrap()
    else {
        panic!("expected an inspection");
    };
    let saved = json!({"cell":candidates["Deal"][0]["cell"],"namespace":"deals","name":"Deal"});
    let domain = candidates
        .as_object()
        .unwrap()
        .keys()
        .find_map(|key| key.strip_prefix("amount\0"))
        .unwrap();
    let settings = Settings::with_environment(&directory.0, Default::default()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let shutdown = CancellationToken::new();
    let stop = shutdown.clone();
    let server = tokio::spawn(async move {
        serve(listener, settings, Arc::new(Fixture), stop, ACCESS.into()).await
    });
    let client = client_builder().build().unwrap();
    let open = |selector: Value| {
        let input = json!({"selector": selector});
        post(&client, &base, ACCESS, "/api/explorer/open", input)
    };
    let by_cell = open(json!({"saved":saved})).await;
    assert_eq!(by_cell.status(), 200);
    let by_cell: Value = by_cell.json().await.unwrap();
    let by_name = open(json!({"path":"deals.Deal"})).await;
    assert_eq!(by_name.status(), 200);
    let by_name: Value = by_name.json().await.unwrap();
    assert_eq!(by_name["document"], by_cell["document"]);
    let missing = open(json!({"path":"deals.Missing"})).await;
    assert_eq!(missing.status(), 404);
    assert!(missing.text().await.unwrap().contains("deals.Missing"));
    // The metric key includes its domain, which a namespace path cannot name.
    let metric = open(json!({"path":"deals.amount"})).await;
    assert_eq!(metric.status(), 422);
    let error = metric.text().await.unwrap();
    assert!(error.contains("deals.amount") && error.contains(domain));
    shutdown.cancel();
    server.await.unwrap().unwrap();
    model.shutdown();
}
