use super::*;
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
    ) -> snowflake::BackendFuture<'a> {
        Box::pin(async move {
            Ok(
                json!({"columns":[],"rows":[],"rowCount":0,"truncated":false,"database":database,"elapsedMs":1,"executedSql":preview["sql"]}),
            )
        })
    }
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

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &to.join(entry.file_name()));
        } else {
            fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
}
async fn wait_file(path: &Path) {
    // A fresh disk owner validates SDK artifacts before entering the mocked
    // dispatcher. This is a bounded readiness wait, not a startup speed gate.
    for _ in 0..3000 {
        if path.is_file() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("missing marker {}", path.display());
}
#[tokio::test]
async fn disconnect_drops_queued_work_keeps_started_worker_and_reloads_changed_inputs() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let directory = Directory::new();
    let root = &directory.0;
    copy_tree(&repository.join("lua/typeql"), &root.join("lua/typeql"));
    fs::create_dir_all(root.join("lua/sample")).unwrap();
    fs::write(
        root.join("typeql.json"),
        r#"{"entrypoint":"sample.project"}"#,
    )
    .unwrap();
    fs::create_dir_all(root.join("app/target/release")).unwrap();
    fs::copy(
        repository.join(format!(
            "app/target/release/typeql-lsp{}",
            std::env::consts::EXE_SUFFIX
        )),
        root.join(format!(
            "app/target/release/typeql-lsp{}",
            std::env::consts::EXE_SUFFIX
        )),
    )
    .unwrap();
    fs::write(root.join("external.lua"), "return 'String'").unwrap();
    fs::write(root.join("lua/sample/project.lua"),r#"
local tq=require('typeql');local kind=require('external')
return function()
 local count=assert(io.open('builds','a'));count:write('x');count:close()
 local project=tq.project();local model=project:dimension{name='Model',metrics={field=tq.returns(tq[kind]),other=tq.returns(tq.Number)}}
 return {project=project,base={Model=model},dimensions={},tables={},queries={},metrics={}}
end
"#).unwrap();
    let dispatcher = root.join("lua/typeql/explorer.lua");
    let source=fs::read_to_string(&dispatcher).unwrap().replace("function M.run(registry, args, request)",r#"function M.run(registry, args, request)
 if args[2]=='--inspect' then
   local calls=assert(io.open('calls','a'));calls:write(args[1]..'\n');calls:close()
   local slow=io.open('slow','r')
   if slow then slow:close();local marker=assert(io.open('running','w'));marker:write('ready');marker:close();local deadline=os.clock()+0.3;while os.clock()<deadline do end end
 end
"#);
    fs::write(dispatcher, source).unwrap();
    let settings = Settings::with_environment(root, std::collections::HashMap::new()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let shutdown = CancellationToken::new();
    let stop = shutdown.clone();
    let server = tokio::spawn(async move {
        serve(listener, settings, Arc::new(Fixture), stop, ACCESS.into()).await
    });
    let client = client_builder().build().unwrap();
    let path = "/api/inspect?path=base.Model.field";
    assert_eq!(get(&client, &base, path).await["typeLabel"], "String");
    assert_eq!(fs::read(root.join("builds")).unwrap().len(), 1);
    get(&client, &base, path).await;
    assert_eq!(
        fs::read_to_string(root.join("calls"))
            .unwrap()
            .lines()
            .count(),
        2,
        "completed Explorer responses must not be retained"
    );
    fs::write(root.join("slow"), "").unwrap();
    let c = client.clone();
    let url = format!("{base}{path}");
    let first = tokio::spawn(async move { c.get(url).send().await });
    wait_file(&root.join("running")).await;
    let c = client.clone();
    let url = format!("{base}/api/inspect?path=base.Model.other");
    let queued = tokio::spawn(async move { c.get(url).send().await });
    tokio::time::sleep(Duration::from_millis(40)).await;
    queued.abort();
    let _ = queued.await;
    first.abort();
    let _ = first.await;
    let joined = get(&client, &base, path).await;
    assert_eq!(joined["typeLabel"], "String");
    assert_eq!(fs::read(root.join("builds")).unwrap().len(), 1);
    assert_eq!(
        fs::read_to_string(root.join("calls"))
            .unwrap()
            .lines()
            .count(),
        3,
        "disconnected queued work should be discarded and started work shared"
    );
    fs::remove_file(root.join("slow")).unwrap();
    fs::remove_file(root.join("running")).unwrap();
    let dependency = root.join("external.lua");
    let modified = fs::metadata(&dependency).unwrap().modified().unwrap();
    fs::write(&dependency, "return 'Number'").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&dependency)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(modified))
        .unwrap();
    assert_eq!(get(&client, &base, path).await["typeLabel"], "Number");
    assert_eq!(fs::read(root.join("builds")).unwrap().len(), 2);
    // Only SDK adapter files in the fixture are changed.
    use std::io::Write;
    fs::OpenOptions::new()
        .append(true)
        .open(root.join("lua/typeql/native.lua"))
        .unwrap()
        .write_all(b"\n-- fixture-change\n")
        .unwrap();
    assert_eq!(get(&client, &base, path).await["typeLabel"], "Number");
    assert_eq!(
        fs::read(root.join("builds")).unwrap().len(),
        2,
        "an SDK comment must not execute the project factory"
    );
    fs::write(root.join("slow"), "").unwrap();
    let c = client.clone();
    let url = format!("{base}{path}");
    let during = tokio::spawn(async move {
        let response = c.get(url).send().await.unwrap();
        (response.status(), response.json::<Value>().await.unwrap())
    });
    wait_file(&root.join("running")).await;
    fs::write(&dependency, "return 'String'").unwrap();
    let (status, failure) = during.await.unwrap();
    assert_eq!(status, 409, "{failure}");
    assert_eq!(get(&client, &base, path).await["typeLabel"], "String");
    assert_eq!(fs::read(root.join("builds")).unwrap().len(), 3);
    shutdown.cancel();
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn snapshot_explorer_keeps_generation_on_derived_links() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let directory = Directory::new();
    fs::create_dir(directory.0.join("examples")).unwrap();
    fs::copy(
        repository.join("examples/project.lua"),
        directory.0.join("examples/project.lua"),
    )
    .unwrap();
    fs::write(
        directory.0.join("typeql.json"),
        json!({"library":repository,"entrypoint":"examples.project"}).to_string(),
    )
    .unwrap();
    let settings = Settings::with_environment(&directory.0, Default::default()).unwrap();
    let app = App::new(
        settings,
        Arc::new(Fixture),
        12345,
        CancellationToken::new(),
        ACCESS.into(),
    )
    .unwrap();
    app.explore(vec![
        "--explorer".into(),
        json!({"method":"resource"}).to_string(),
    ])
    .await
    .unwrap();
    // Force the next request through Contexts; the following one reads the
    // same published model directly in the HTTP handler.
    app.reader.write().unwrap().take();
    let args = vec!["--explorer".into(), json!({"method":"fixture_view","document":{"version":1,"kind":"dimension","name":"Derived","reference":"dimension1","types":[{"name":"Derived","reference":"dimension1"}],"metrics":[]},"objectUrl":"/m/base.Item?ref=dimension1","graph":{},"options":{}}).to_string()];
    let queued = app.explore(args.clone()).await.unwrap();
    let (host, pool) = app
        .reader
        .read()
        .unwrap()
        .clone()
        .expect("the first request must publish a snapshot");
    let packet = host
        .read_model(pool, json!({"kind":"explorer","args":args}))
        .unwrap();
    assert!(
        !packet.is_null(),
        "this regression must exercise the snapshot branch"
    );
    let snapshot = app.explore(args).await.unwrap();
    assert!(snapshot["version"].is_string(), "{snapshot}");
    assert!(
        snapshot.to_string().contains("generation=fixture"),
        "{snapshot}"
    );
    let mut comparable = snapshot.clone();
    comparable.as_object_mut().unwrap().remove("freshness");
    let mut queued = queued;
    queued.as_object_mut().unwrap().remove("freshness");
    assert_eq!(comparable, queued);
    assert_eq!(
        snapshot,
        response_freshness(
            address::decorate(packet["result"].clone(), None),
            packet["freshness"].clone()
        )
    );
}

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
    ) -> snowflake::BackendFuture<'a> {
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
    fs::create_dir(directory.0.join("examples")).unwrap();
    fs::copy(
        repository.join("examples/project.lua"),
        directory.0.join("examples/project.lua"),
    )
    .unwrap();
    fs::write(
        directory.0.join("typeql.json"),
        json!({"library":repository,"entrypoint":"examples.project"}).to_string(),
    )
    .unwrap();
    let settings =
        Settings::with_environment(&directory.0, std::collections::HashMap::new()).unwrap();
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
    let token = get(&client, &base, "/api/session").await["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let compiled: Value = post(
        &client,
        &base,
        &token,
        "/api/compile",
        json!({"name":"queries.items"}),
    )
    .await
    .json()
    .await
    .unwrap();
    assert!(compiled["generation"].is_string(), "{compiled}");
    let repeated: Value = post(
        &client,
        &base,
        &token,
        "/api/compile",
        json!({"name":"queries.items"}),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(
        compiled["generation"], repeated["generation"],
        "unchanged preview inputs must retain their generation"
    );
    let payload = json!({"selector":{"path":"queries.items"},"generation":compiled["generation"],"database":"FIXTURE_DB","parameters":{}});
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

#[tokio::test]
async fn live_expression_locators_follow_the_owner_and_current_source() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let directory = Directory::new();
    let root = &directory.0;
    copy_tree(&repository.join("lua/typeql"), &root.join("lua/typeql"));
    fs::create_dir_all(root.join("app/target/release")).unwrap();
    fs::copy(
        repository.join(format!(
            "app/target/release/typeql-lsp{}",
            std::env::consts::EXE_SUFFIX
        )),
        root.join(format!(
            "app/target/release/typeql-lsp{}",
            std::env::consts::EXE_SUFFIX
        )),
    )
    .unwrap();
    fs::create_dir_all(root.join("lua/sample")).unwrap();
    fs::write(
        root.join("typeql.json"),
        r#"{"entrypoint":"sample.project"}"#,
    )
    .unwrap();
    fs::write(
        root.join("lua/sample/project.lua"),
        r#"local tq=require('typeql')
return function()
 local p=tq.project()
 local Model=p:dimension{name='Model',identity=tq.Number,metrics={value=tq.returns(tq.Number)}}
 Model:from(Model:materialized_as{database='test',table='models'})
 return {project=p,base={Model=Model},dimensions={},tables={},metrics={},queries={}}
end
"#,
    )
    .unwrap();
    let source="local p=require('sample.project')()\ndo\n local value=p.base.Model\n local selected=value:select{'id'}\n local result=selected\nend\ndo\n local value=p.base.Model\n local selected=value:select{'value'}\n local result=selected\nend\n";
    let file = root.join("consumer.lua");
    fs::write(&file, source).unwrap();
    let uri = crate::worker::file_uri(&file);
    let documents: crate::live::Documents = Default::default();
    documents.write().unwrap().insert(
        uri.clone(),
        crate::requests::Document {
            text: source.into(),
            version: Some(1),
            probe_offsets: crate::syntax::probe_offsets(source).unwrap(),
        },
    );
    let bridge = crate::live::serve(root, documents.clone()).unwrap();
    let settings = Settings::with_environment(root, std::collections::HashMap::new()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let shutdown = CancellationToken::new();
    let stop = shutdown.clone();
    let server = tokio::spawn(async move {
        serve(listener, settings, Arc::new(Fixture), stop, ACCESS.into()).await
    });
    let client = client_builder()
        .timeout(Duration::from_secs(60))
        .build()
        .unwrap();
    let token = get(&client, &base, "/api/session").await["token"]
        .as_str()
        .unwrap()
        .to_owned();
    async fn hover(
        client: &reqwest::Client,
        base: &str,
        token: &str,
        provider: &str,
        line: u32,
    ) -> Value {
        let response=post(client,base,token,"/api/code/lsp",json!({"operation":"hover","path":"consumer.lua","position":{"line":line,"character":15},"locator":{"provider":provider}})).await;
        let status = response.status();
        let value: Value = response.json().await.unwrap();
        assert_eq!(status, 200, "{value}");
        let markdown = value["contents"]["value"].as_str().unwrap();
        let captures = regex::Regex::new(r"\[Открыть SQL и результат ↗\]\(([^)]+)\)").unwrap();
        let link = captures
            .captures(markdown)
            .unwrap()
            .get(1)
            .unwrap()
            .as_str();
        let url = reqwest::Url::parse(link).unwrap();
        let hex = url.path().strip_prefix("/e/").unwrap();
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect::<Vec<_>>();
        let locator: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(locator["provider"], provider);
        json!({"locator":locator})
    }
    async fn compile(client: &reqwest::Client, base: &str, token: &str, selector: &Value) -> Value {
        let response = post(
            client,
            base,
            token,
            "/api/compile",
            json!({"selector":selector}),
        )
        .await;
        let status = response.status();
        let value: Value = response.json().await.unwrap();
        assert_eq!(status, 200, "{value}");
        value
    }
    let saved_graph = get(&client, &base, "/api/graph").await;
    assert!(saved_graph["nodes"].is_array(), "{saved_graph}");
    let first = hover(&client, &base, &token, &bridge.endpoint, 4).await;
    let other_documents: crate::live::Documents = Default::default();
    *other_documents.write().unwrap() = documents.read().unwrap().clone();
    let other_bridge = crate::live::serve(root, other_documents).unwrap();
    let (owner_a, owner_b) = tokio::join!(
        hover(&client, &base, &token, &bridge.endpoint, 4),
        hover(&client, &base, &token, &other_bridge.endpoint, 4)
    );
    assert_ne!(
        owner_a, owner_b,
        "identical requests retain their own provider"
    );
    let second = hover(&client, &base, &token, &bridge.endpoint, 9).await;
    assert_ne!(first, second);
    let original = compile(&client, &base, &token, &first).await;
    let other = compile(&client, &base, &token, &second).await;
    assert_ne!(original["sql"], other["sql"]);
    let changed = source.replacen("{'id'}", "{'value'}", 1);
    documents.write().unwrap().get_mut(&uri).unwrap().text = changed;
    let updated = compile(&client, &base, &token, &first).await;
    assert_eq!(updated["sql"], other["sql"]);
    assert_ne!(updated["generation"], original["generation"]);
    let model_file = root.join("lua/sample/project.lua");
    let saved_model = fs::read_to_string(&model_file).unwrap();
    let draft_model =
        saved_model.replace("value=tq.returns(tq.Number)", "value=tq.returns(tq.Bool)");
    assert_ne!(saved_model, draft_model);
    documents.write().unwrap().insert(
        crate::platform::file_uri(&model_file),
        crate::requests::Document {
            text: draft_model.clone(),
            version: Some(2),
            probe_offsets: crate::syntax::probe_offsets(&draft_model).unwrap(),
        },
    );
    let private = compile(&client, &base, &token, &first).await;
    assert_ne!(private["generation"], updated["generation"]);
    let still_saved = get(&client, &base, "/api/graph").await;
    assert_eq!(
        still_saved["nodes"], saved_graph["nodes"],
        "a provider must not replace the saved snapshot pool"
    );
    assert_eq!(still_saved["edges"], saved_graph["edges"]);
    assert_eq!(
        post(
            &client,
            &base,
            &token,
            "/api/execute",
            json!({"selector":first,"generation":original["generation"],"parameters":{}})
        )
        .await
        .status(),
        409
    );
    documents.write().unwrap().clear();
    assert_eq!(
        compile(&client, &base, &token, &first).await["sql"],
        original["sql"]
    );
    drop(bridge);
    assert_eq!(
        post(
            &client,
            &base,
            &token,
            "/api/compile",
            json!({"selector":first})
        )
        .await
        .status(),
        409
    );
    // A failed/closed context must not poison context-free catalog requests.
    let catalog = client
        .get(format!("{base}/api/catalog"))
        .send()
        .await
        .unwrap();
    let freshness: Value =
        serde_json::from_str(catalog.headers()["X-TypeQL-Freshness"].to_str().unwrap()).unwrap();
    assert_eq!(freshness["state"], "current");
    assert!(
        catalog.json::<Value>().await.unwrap().is_array(),
        "freshness must not change an array API's shape"
    );
    // Missing disk files remain visible only through their live owner.
    fs::remove_file(&file).unwrap();
    let locator = json!({"provider":other_bridge.endpoint});
    let encoded: String = serde_json::to_vec(&locator)
        .unwrap()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(
        get(
            &client,
            &base,
            &format!("/api/code/file?path=consumer.lua&context={encoded}")
        )
        .await["source"],
        source
    );
    assert_eq!(
        client
            .get(format!("{base}/api/code/file?path=consumer.lua"))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert!(
        !root.join(".typeql/previews").exists(),
        "no snapshots written"
    );
    shutdown.cancel();
    server.await.unwrap().unwrap();
}
// Optional externally owned HTTP regression suite; ordinary SDK tests need no consumer.
include!(concat!(env!("OUT_DIR"), "/consumer_contract.rs"));
