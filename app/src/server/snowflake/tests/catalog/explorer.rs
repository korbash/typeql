//! Exercise the real HTTP reader against the same two releases as the CLI.
//! Only the Snowflake API is replaced. No process-wide environment changes.
use crate::web::{self, settings::Settings, ApiResult, BackendFuture, QueryBackend};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};
use tokio_util::sync::CancellationToken;
use typeql_protocol::{read_manifest::ReadManifest, refresh::AccessScope};

struct Reader {
    manifest: ReadManifest,
    calls: AtomicUsize,
}

impl QueryBackend for Reader {
    fn databases(&self) -> ApiResult<Value> {
        Ok(json!([{"id":"PHYSICAL","engine":"snowflake","name":"PHYSICAL"}]))
    }
    fn active_release<'a>(
        &'a self,
        scope: &'a AccessScope,
        _: CancellationToken,
    ) -> BackendFuture<'a> {
        assert_eq!(scope, &self.manifest.scope);
        Box::pin(async move { Ok(json!({"manifest": self.manifest, "predecessors": []})) })
    }
    fn execute<'a>(
        &'a self,
        database: String,
        preview: Value,
        _: Value,
        _: usize,
        _: CancellationToken,
    ) -> BackendFuture<'a> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            Ok(
                json!({"database":database, "elapsedMs":1, "columns":[], "rows":[], "rowCount":0,
                "truncated":false, "executedSql":preview["sql"]}),
            )
        })
    }
}

#[tokio::main(flavor = "current_thread")]
pub(super) async fn check(root: &Path, owner: &Path, manifest: &ReadManifest, expected: &str) {
    let token = "b".repeat(64);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mut env = std::collections::HashMap::from([
        ("SNOWFLAKE_DATABASE".into(), "PHYSICAL".into()),
        (
            "TYPEQL_READ_SCOPE".into(),
            serde_json::to_string(&manifest.scope).unwrap(),
        ),
    ]);
    for pinned in [false, true] {
        if pinned {
            env.insert(
                "TYPEQL_SNOWFLAKE_OWNER".into(),
                owner.to_str().unwrap().into(),
            );
        }
        let settings = Settings::with_environment(root, env.clone()).unwrap();
        let reader = Arc::new(Reader {
            manifest: manifest.clone(),
            calls: AtomicUsize::new(0),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/api", listener.local_addr().unwrap());
        let stop = CancellationToken::new();
        let server = tokio::spawn(web::serve_owned(
            listener,
            settings,
            reader.clone(),
            stop.clone(),
            None,
            token.clone(),
        ));
        let post = |path: &str, body: Value| {
            client
                .post(format!("{base}/{path}"))
                .header("X-TypeQL-Token", &token)
                .json(&body)
                .send()
        };
        for file in ["active.lua", "ordinary.lua"] {
            let preview = post("compile", json!({"name":file})).await.unwrap();
            let status = preview.status();
            let preview: Value = preview.json().await.unwrap();
            assert_eq!(status, 200, "{file}: {preview}");
            let response = post(
                "execute",
                json!({"selector":preview["selector"],
                "generation":preview["generation"],"parameters":{}}),
            )
            .await
            .unwrap();
            let status = response.status();
            let result: Value = response.json().await.unwrap();
            if !pinned && file == "active.lua" {
                assert_eq!(status, 503, "{result}");
                assert!(result["error"]
                    .as_str()
                    .unwrap()
                    .contains("missing pinned Snowflake input routes"));
                assert_eq!(reader.calls.load(Ordering::SeqCst), 0);
                continue;
            }
            assert_eq!(status, 200, "{file}: {result}");
            assert_eq!(result["release"], manifest.release);
            assert_eq!(result["commit"], manifest.commit);
            let sql = result["executedSql"].as_str().unwrap();
            if file == "active.lua" {
                // The caller replays this exact statement alongside CLI SQL.
                assert_eq!(sql, expected);
            } else {
                assert!(
                    sql.contains(&manifest.release)
                        && !sql.contains("LANDING")
                        && !sql.contains("_TQ_ACCEPTED"),
                    "{sql}"
                );
            }
        }
        assert_eq!(
            reader.calls.load(Ordering::SeqCst),
            if pinned { 2 } else { 1 }
        );
        stop.cancel();
        server.await.unwrap().unwrap();
    }
}
