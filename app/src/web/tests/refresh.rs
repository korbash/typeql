use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::Notify;

#[derive(Default)]
struct Requests {
    started: Notify,
    finish: Notify,
    executions: AtomicUsize,
    replacements: AtomicUsize,
}
struct Client {
    requests: Arc<Requests>,
    original: bool,
}
impl QueryBackend for Client {
    fn can_refresh(&self) -> bool {
        true
    }
    fn refreshed(&self, _: &execution::ExecutionLimits) -> ApiResult<Arc<dyn QueryBackend>> {
        self.requests.replacements.fetch_add(1, Ordering::SeqCst);
        if !self.original {
            return Err(ApiError::new(500, "private diagnostic"));
        }
        Ok(Arc::new(Client {
            requests: self.requests.clone(),
            original: false,
        }))
    }
    fn databases(&self) -> ApiResult<Value> {
        Fixture.databases()
    }
    fn execute<'a>(
        &'a self,
        database: String,
        preview: Value,
        parameters: Value,
        limit: usize,
        cancel: CancellationToken,
    ) -> BackendFuture<'a> {
        Box::pin(async move {
            self.requests.executions.fetch_add(1, Ordering::SeqCst);
            if self.original {
                self.requests.started.notify_one();
                self.requests.finish.notified().await;
            }
            let mut result = Fixture
                .execute(database, preview, parameters, limit, cancel)
                .await?;
            result["elapsedMs"] = if self.original { json!(1) } else { json!(2) };
            Ok(result)
        })
    }
}

#[tokio::test]
async fn refresh_keeps_in_flight_requests_and_rolls_back_local_failure() {
    let dir = Directory::new();
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    fs::write(
        dir.0.join("typeql.json"),
        json!({"library":sdk}).to_string(),
    )
    .unwrap();
    fs::write(dir.0.join("item.lua"), HTTP_MODEL).unwrap();
    let model = crate::model_builder::ModelBuilder::owned(
        crate::workspace::Workspace::load(&dir.0).unwrap(),
    )
    .unwrap();
    model.register_owner();
    let settings = Settings::with_environment(&dir.0, Default::default()).unwrap();
    let requests = Arc::new(Requests::default());
    let backend = Arc::new(Client {
        requests: requests.clone(),
        original: true,
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let stop = CancellationToken::new();
    let server = tokio::spawn(serve(
        listener,
        settings,
        backend,
        stop.clone(),
        ACCESS.into(),
    ));
    let first = client_builder().build().unwrap();
    let second = client_builder().build().unwrap();
    assert_eq!(
        get(&first, &base, "/api/session").await["canRefreshConnection"],
        true
    );
    let path = "/api/connection/refresh";
    assert_eq!(
        post(&second, &base, "invalid", path, json!({}))
            .await
            .status(),
        403
    );
    assert_eq!(
        post(
            &second,
            &base,
            ACCESS,
            path,
            json!({"profile":"unexpected"})
        )
        .await
        .status(),
        400
    );
    assert_eq!(requests.replacements.load(Ordering::SeqCst), 0);
    let preview: Value = post(
        &first,
        &base,
        ACCESS,
        "/api/compile",
        json!({"name":"item.lua"}),
    )
    .await
    .json()
    .await
    .unwrap();
    assert!(preview["generation"].is_string(), "{preview}");
    let payload =
        json!({"selector":preview["selector"],"generation":preview["generation"],"parameters":{}});
    let read = |client: reqwest::Client| {
        let base = base.clone();
        let body = payload.clone();
        async move {
            let response = post(&client, &base, ACCESS, "/api/execute", body).await;
            let status = response.status();
            let result: Value = response.json().await.unwrap();
            assert_eq!(status, 200, "{result}");
            result
        }
    };
    let pending = tokio::spawn(read(first));
    tokio::time::timeout(Duration::from_secs(10), requests.started.notified())
        .await
        .unwrap();
    assert_eq!(
        post(&second, &base, ACCESS, path, json!({})).await.status(),
        200
    );
    assert_eq!(requests.executions.load(Ordering::SeqCst), 1);
    assert_eq!(read(second.clone()).await["elapsedMs"], 2);
    let rejected = post(&second, &base, ACCESS, path, json!({})).await;
    assert_eq!(rejected.status(), 503);
    assert!(!rejected
        .text()
        .await
        .unwrap()
        .contains("private diagnostic"));
    assert_eq!(read(second).await["elapsedMs"], 2);
    requests.finish.notify_one();
    assert_eq!(pending.await.unwrap()["elapsedMs"], 1);
    assert_eq!(requests.executions.load(Ordering::SeqCst), 3);
    assert_eq!(requests.replacements.load(Ordering::SeqCst), 2);
    stop.cancel();
    server.await.unwrap().unwrap();
    model.shutdown();
}

#[tokio::test]
async fn snowflake_refresh_validates_local_configuration_without_a_network_request() {
    let limits = execution::ExecutionLimits::default();
    let mut config = settings::SnowflakeConfig::default();
    assert!(!Snowflake::new(config.clone(), &limits)
        .unwrap()
        .can_refresh());
    config.account = "fixture".into();
    config.user = "fixture".into();
    config.database = "fixture".into();
    config.private_key = "invalid PEM".into();
    let broken = Snowflake::new(config.clone(), &limits).unwrap();
    assert!(broken.refreshed(&limits).is_err());
    config.private_key = "op://fixture/reader/key".into();
    let original = Snowflake::new(config, &limits).unwrap();
    let renewed = original.refreshed(&limits).unwrap();
    assert_eq!(original.databases().unwrap(), renewed.databases().unwrap());
    assert!(renewed.can_refresh());
}
