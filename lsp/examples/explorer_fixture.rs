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
        Ok(json!([{"id":"SQLMESH_DB","name":"Fixture warehouse","engine":"snowflake"}]))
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
    let root = std::env::var("TYPEQL_ROOT")
        .unwrap_or_else(|_| std::env::current_dir().unwrap().to_string_lossy().into());
    let mut settings = Settings::load(Path::new(&root)).unwrap();
    settings.snowflake.database = "SQLMESH_DB".into();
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
    web::serve(listener, settings, Arc::new(Fixture), shutdown)
        .await
        .unwrap();
}
