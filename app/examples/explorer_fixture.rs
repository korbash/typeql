//! Development-only HTTP fixture. Exercises the real Rust server and Lua worker
//! while keeping browser SQL tests independent of Snowflake credentials.
use serde_json::{json, Value};
use std::{path::Path, sync::Arc};
use tokio_util::sync::CancellationToken;
use typeql_lsp::web::{
    self,
    settings::Settings,
    snowflake::{BackendFuture, QueryBackend},
    ApiResult,
};
struct Fixture;
impl QueryBackend for Fixture {
    fn databases(&self) -> ApiResult<Value> {
        Ok(json!([{"id":"FIXTURE_DB","name":"Fixture warehouse","engine":"snowflake"}]))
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
                json!({"columns":[{"name":"date","displayName":"date","type":"type/Date"},{"name":"purchases","displayName":"purchases","type":"type/Integer"},{"name":"revenue","displayName":"revenue","type":"type/Float"}],"rows":[["2026-09-01",1432,12483.52],["2026-09-02",1528,13921.04],["2026-09-03",1281,null]],"rowCount":3,"truncated":false,"elapsedMs":184,"database":database,"executedSql":format!("{}\nLIMIT 501",preview["sql"].as_str().unwrap_or(""))}),
            )
        })
    }
}
#[tokio::main]
async fn main() {
    // Algorithm fixtures use the rlib directly; model/UI fixtures below use
    // the production EngineHost and disposable embedded-Lua workers.
    if std::env::args().any(|arg| arg == "--evaluate") {
        use std::io::Read;
        let mut input = String::new();
        std::io::stdin().read_to_string(&mut input).unwrap();
        // These two legacy presentation hints were never consumed.
        let mut packet: Value = serde_json::from_str(&input).unwrap();
        if let Some(fields) = packet.as_object_mut() {
            fields.remove("compact");
            if let Some(options) = fields.get_mut("options").and_then(Value::as_object_mut) {
                options.remove("data");
            }
        }
        let result = serde_json::from_value::<typeql_core::read_model::ExplorerRead>(packet)
            .map_err(|error| error.to_string())
            .and_then(|request| {
                request
                    .evaluate_fixture()
                    .map_err(|error| error.to_string())
            });
        match result {
            Ok(value) => println!("{}", value),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        return;
    }
    let root = std::env::var("TYPEQL_ROOT")
        .unwrap_or_else(|_| std::env::current_dir().unwrap().to_string_lossy().into());
    let mut settings = Settings::load(Path::new(&root)).unwrap();
    settings.snowflake.database = "FIXTURE_DB".into();
    if let Ok(directory) = std::env::var("TYPEQL_STATIC_DIR") {
        settings.static_dir = directory.into();
    }
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", settings.port))
        .await
        .unwrap();
    let shutdown = CancellationToken::new();
    let stop = shutdown.clone();
    tokio::spawn(async move {
        #[cfg(unix)]
        {
            let mut term =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).unwrap();
            tokio::select! { _ = term.recv()=>{}, _ = tokio::signal::ctrl_c()=>{} }
        }
        #[cfg(not(unix))]
        let _ = tokio::signal::ctrl_c().await;
        stop.cancel();
    });
    let access_token = std::env::var("TYPEQL_HTTP_ACCESS_TOKEN")
        .expect("fixture requires a private launch capability");
    web::serve(
        listener,
        settings,
        Arc::new(Fixture),
        shutdown,
        access_token,
    )
    .await
    .unwrap();
}
