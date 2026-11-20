use super::{auth::Auth, query::bind_parameters, settings::SnowflakeConfig, ApiError, ApiResult};
use serde_json::{json, Value};
use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};
use tokio_util::sync::CancellationToken;
pub type BackendFuture<'a> = Pin<Box<dyn Future<Output = ApiResult<Value>> + Send + 'a>>;
pub trait QueryBackend: Send + Sync {
    fn databases(&self) -> ApiResult<Value>;
    fn execute<'a>(
        &'a self,
        database: String,
        preview: Value,
        parameters: Value,
        limit: usize,
        cancel: CancellationToken,
    ) -> BackendFuture<'a>;
}
pub struct Snowflake {
    config: SnowflakeConfig,
    auth: Auth,
    client: reqwest::Client,
    origin: String,
    options: Options,
}
#[derive(Clone)]
struct Options {
    attempts: usize,
    delay: Duration,
    request_timeout: Duration,
    query_timeout: Duration,
    poll: Duration,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            attempts: 3,
            delay: Duration::from_millis(500),
            request_timeout: Duration::from_secs(10),
            query_timeout: Duration::from_secs(180),
            poll: Duration::from_millis(500),
        }
    }
}
struct Operation {
    cancel: CancellationToken,
    deadline: Instant,
}
impl Operation {
    fn check(&self) -> ApiResult<()> {
        if self.cancel.is_cancelled() {
            Err(ApiError::new(499, "Запрос отменён"))
        } else if Instant::now() >= self.deadline {
            Err(ApiError::new(504, "Истекло время ожидания Snowflake"))
        } else {
            Ok(())
        }
    }
    async fn wait<T>(&self, future: impl Future<Output = T>) -> ApiResult<T> {
        self.check()?;
        tokio::select! {biased;_ = self.cancel.cancelled()=>Err(ApiError::new(499,"Запрос отменён")),_ = tokio::time::sleep_until(self.deadline.into())=>Err(ApiError::new(504,"Истекло время ожидания Snowflake")),result=future=>Ok(result)}
    }
    async fn pause(&self, duration: Duration) -> ApiResult<()> {
        self.wait(tokio::time::sleep(duration)).await
    }
}
fn statement_path(handle: Option<&str>) -> ApiResult<String> {
    let handle = handle
        .filter(|h| super::matches(r"(?i)^[a-f0-9-]{36}$", h))
        .ok_or_else(|| ApiError::new(502, "Snowflake вернул некорректный идентификатор запроса"))?;
    Ok(format!("/api/v2/statements/{handle}"))
}
fn retry_after(value: Option<&str>) -> Duration {
    let Some(value) = value else {
        return Duration::ZERO;
    };
    if let Ok(seconds) = value.parse::<u64>() {
        return Duration::from_secs(seconds);
    }
    httpdate::parse_http_date(value)
        .ok()
        .and_then(|t| t.duration_since(SystemTime::now()).ok())
        .unwrap_or_default()
}
fn column_type(column: &Value) -> &'static str {
    match column["type"]
        .as_str()
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "fixed" => {
            if column["scale"].as_u64().unwrap_or(0) == 0 {
                "type/Integer"
            } else {
                "type/Decimal"
            }
        }
        "real" => "type/Float",
        "boolean" => "type/Boolean",
        "date" => "type/Date",
        "time" => "type/Time",
        "timestamp_ntz" | "timestamp_ltz" | "timestamp_tz" => "type/DateTime",
        _ => "type/Text",
    }
}
fn decode(value: &Value, column: &Value) -> Value {
    let Some(text) = value.as_str() else {
        return value.clone();
    };
    match column["type"]
        .as_str()
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "boolean" => json!(text == "true" || text == "1"),
        "real" => text
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map_or_else(|| value.clone(), |n| json!(n)),
        "array" => {
            serde_json::from_str::<Vec<Value>>(text).map_or_else(|_| value.clone(), Value::Array)
        }
        "fixed" => {
            let number = text.parse::<f64>().ok().filter(|n| n.is_finite());
            if column["scale"].as_u64().unwrap_or(0) == 0 {
                number
                    .filter(|n| n.fract() == 0.0 && n.abs() <= 9007199254740991.0)
                    .map_or_else(|| value.clone(), |n| json!(n as i64))
            } else {
                let digits = text
                    .trim_start_matches(['+', '-'])
                    .trim_start_matches('0')
                    .replace('.', "")
                    .len();
                number
                    .filter(|_| digits <= 15)
                    .map_or_else(|| value.clone(), |n| json!(n))
            }
        }
        _ => value.clone(),
    }
}
fn append_rows(rows: &mut Vec<Value>, data: &Value, columns: usize, bound: usize) -> ApiResult<()> {
    let data = data["data"]
        .as_array()
        .filter(|a| {
            a.iter()
                .all(|r| r.as_array().is_some_and(|r| r.len() == columns))
        })
        .ok_or_else(|| ApiError::new(502, "Snowflake вернул некорректные строки результата"))?;
    rows.extend(data.iter().take(bound.saturating_sub(rows.len())).cloned());
    Ok(())
}
impl Snowflake {
    pub fn new(config: SnowflakeConfig) -> ApiResult<Arc<Self>> {
        let origin = format!("https://{}.snowflakecomputing.com", config.account);
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(ApiError::internal)?;
        Ok(Arc::new(Self {
            auth: Auth::new(config.clone()),
            config,
            origin,
            client,
            options: Options::default(),
        }))
    }
    async fn request(
        &self,
        path: &str,
        body: Option<Value>,
        operation: &Operation,
        attempts: usize,
    ) -> ApiResult<(u16, Value)> {
        operation.check()?;
        let token = operation.wait(self.auth.token()).await??;
        let mut url =
            reqwest::Url::parse(&format!("{}{path}", self.origin)).map_err(ApiError::internal)?;
        for attempt in 1..=attempts {
            operation.check()?;
            if attempt > 1 && body.is_some() && url.path() == "/api/v2/statements" {
                url.query_pairs_mut().append_pair("retry", "true");
            }
            let request = if let Some(body) = &body {
                self.client.post(url.clone()).body(body.to_string())
            } else {
                self.client.get(url.clone())
            };
            let request = request
                .bearer_auth(&token)
                .header("X-Snowflake-Authorization-Token-Type", "KEYPAIR_JWT")
                .header("Accept", "application/json")
                .header("Content-Type", "application/json")
                .header("User-Agent", "TypeQL-Explorer/0.1");
            let response = operation
                .wait(tokio::time::timeout(self.options.request_timeout, async {
                    let response = request.send().await.map_err(|e| {
                        (
                            e.is_timeout() || e.is_connect() || e.is_body() || e.is_request(),
                            "network".to_owned(),
                            Duration::ZERO,
                        )
                    })?;
                    let status = response.status().as_u16();
                    if [408, 429, 500, 502, 503, 504].contains(&status) {
                        return Err((
                            true,
                            format!("HTTP {status}"),
                            retry_after(
                                response
                                    .headers()
                                    .get("retry-after")
                                    .and_then(|v| v.to_str().ok()),
                            ),
                        ));
                    }
                    if !(200..300).contains(&status) && status != 400 && status != 422 {
                        return Ok((status, Value::Null));
                    }
                    let data = response
                        .json::<Value>()
                        .await
                        .map_err(|e| (e.is_body(), "invalid JSON".into(), Duration::ZERO))?;
                    Ok((status, data))
                }))
                .await?;
            let failure = match response {
                Ok(Ok((status, data))) => {
                    if status == 401 || status == 403 {
                        return Err(ApiError::new(403,format!("Snowflake вернул HTTP {status}. Проверьте ключ, пользователя и роль.")));
                    }
                    if status == 400 || status == 422 {
                        return Err(ApiError::new(
                            422,
                            data["message"]
                                .as_str()
                                .unwrap_or("Snowflake отклонил SQL")
                                .replace(&token, "[redacted]")
                                .chars()
                                .take(2000)
                                .collect::<String>(),
                        ));
                    }
                    if !(200..300).contains(&status) {
                        return Err(ApiError::new(
                            502,
                            format!("Snowflake вернул HTTP {status}"),
                        ));
                    }
                    return Ok((status, data));
                }
                Ok(Err(failure)) => failure,
                Err(_) => (true, "timeout".into(), Duration::ZERO),
            };
            if !failure.0 {
                return Err(ApiError::new(
                    502,
                    "Не удалось получить корректный ответ Snowflake",
                ));
            }
            if attempt == attempts || failure.2 > Duration::from_secs(30) {
                return Err(ApiError::new(502,format!("Snowflake не ответил после {attempt} попыток ({}). Попробуйте выполнить запрос ещё раз.",failure.1)));
            }
            let mut randomness = [0; 2];
            let _ = openssl::rand::rand_bytes(&mut randomness);
            let jitter = u16::from_be_bytes(randomness) as f64 / u16::MAX as f64 * 0.5;
            let delay = failure.2.max(
                self.options
                    .delay
                    .mul_f64(2f64.powi(attempt as i32 - 1) + jitter),
            );
            eprintln!(
                "typeql-snowflake: {} retry={} delay={}ms reason={}",
                url.path(),
                attempt + 1,
                delay.as_millis(),
                failure.1
            );
            operation.pause(delay).await?;
        }
        Err(ApiError::new(502, "Snowflake не ответил"))
    }
    async fn cancel(&self, handle: &str) {
        if let Ok(path) = statement_path(Some(handle)) {
            let operation = Operation {
                cancel: CancellationToken::new(),
                deadline: Instant::now() + Duration::from_secs(5),
            };
            let _ = self
                .request(&format!("{path}/cancel"), Some(json!({})), &operation, 1)
                .await;
        }
    }
    async fn query(
        &self,
        database: String,
        preview: Value,
        parameters: Value,
        limit: usize,
        cancel: CancellationToken,
    ) -> ApiResult<Value> {
        if cancel.is_cancelled() {
            return Err(ApiError::new(499, "Запрос отменён"));
        }
        if database.is_empty() || database != self.config.database {
            return Err(ApiError::new(400, "Выберите настроенную Snowflake-базу"));
        }
        if !(1..=2000).contains(&limit) {
            return Err(ApiError::new(400, "Лимит должен быть от 1 до 2000 строк"));
        }
        if preview["dialect"] != "snowflake"
            || !super::query::select(preview["sql"].as_str().unwrap_or(""))
        {
            return Err(ApiError::new(400, "Ожидается скомпилированный SELECT"));
        }
        let bound = bind_parameters(&preview, &parameters)?;
        let query = format!(
            "SELECT * FROM (\n{}\n) AS \"__typeql_preview\" LIMIT {}",
            bound.statement,
            limit + 1
        );
        let operation = Operation {
            cancel,
            deadline: Instant::now() + self.options.query_timeout,
        };
        let started = Instant::now();
        let mut handle = None;
        let mut finished = false;
        let result = async {
            let mut body = json!({
                "statement": query,
                "bindings": bound.bindings,
                "timeout": 120,
                "database": database,
                "parameters": {
                    "multi_statement_count": "1",
                    "query_tag": "typeql-explorer",
                    "timezone": "UTC",
                    "date_output_format": "YYYY-MM-DD",
                    "time_output_format": "HH24:MI:SS.FF9",
                    "timestamp_ntz_output_format": "YYYY-MM-DD\"T\"HH24:MI:SS.FF9",
                    "timestamp_ltz_output_format": "YYYY-MM-DD\"T\"HH24:MI:SS.FF9TZH:TZM",
                    "timestamp_tz_output_format": "YYYY-MM-DD\"T\"HH24:MI:SS.FF9TZH:TZM"
                }
            });
            for (key, value) in [
                ("schema", &self.config.schema),
                ("warehouse", &self.config.warehouse),
                ("role", &self.config.role),
            ] {
                if !value.is_empty() { body[key] = json!(value); }
            }
            let path = format!("/api/v2/statements?async=true&requestId={}", uuid::Uuid::new_v4());
            let mut response = self.request(&path, Some(body), &operation, self.options.attempts).await?;
            handle = response.1["statementHandle"].as_str().map(str::to_owned);
            while response.0 == 202 {
                let path = statement_path(handle.as_deref())?;
                operation.pause(self.options.poll).await?;
                response = self.request(&path, None, &operation, self.options.attempts).await?;
            }
            finished = true;
            let metadata = response.1["resultSetMetaData"].clone();
            let columns = metadata["rowType"].as_array()
                .ok_or_else(|| ApiError::new(502, "Snowflake вернул ответ без описания таблицы"))?;
            let count = metadata["numRows"].as_u64().filter(|n| *n <= 9007199254740991)
                .ok_or_else(|| ApiError::new(502, "Snowflake вернул ответ без описания таблицы"))? as usize;
            let mut rows = Vec::new();
            // Large cells may cause the initial response to omit partition zero.
            if response.1["code"] == "391908" {
                let path = format!("{}?partition=0", statement_path(handle.as_deref())?);
                response = self.request(&path, None, &operation, self.options.attempts).await?;
            }
            append_rows(&mut rows, &response.1, columns.len(), limit + 1)?;
            let partitions = metadata["partitionInfo"].as_array().map_or(1, Vec::len);
            for partition in 1..partitions {
                if rows.len() >= count.min(limit + 1) { break; }
                let path = format!("{}?partition={partition}", statement_path(handle.as_deref())?);
                let next = self.request(&path, None, &operation, self.options.attempts).await?;
                append_rows(&mut rows, &next.1, columns.len(), limit + 1)?;
            }
            operation.check()?;
            if rows.len() < count.min(limit + 1) {
                return Err(ApiError::new(502, "Snowflake вернул неполный результат"));
            }
            let values: Vec<_> = rows.iter().take(limit).map(|row| {
                row.as_array().unwrap().iter().zip(columns).map(|(v,c)| decode(v,c)).collect::<Vec<_>>()
            }).collect();
            let columns: Vec<_> = columns.iter().map(|c| {
                json!({"name": c["name"], "displayName": c["name"], "type": column_type(c)})
            }).collect();
            Ok(json!({
                "columns": columns, "rows": values, "truncated": count > limit,
                "rowCount": rows.len().min(limit), "elapsedMs": started.elapsed().as_millis() as u64,
                "database": database, "executedSql": query
            }))
        }.await;
        if !finished {
            if let Some(handle) = handle {
                self.cancel(&handle).await;
            }
        }
        result
    }
}
impl QueryBackend for Snowflake {
    fn databases(&self) -> ApiResult<Value> {
        if self.config.account.is_empty() || self.config.database.is_empty() {
            return Err(ApiError::new(
                503,
                "Укажите SNOWFLAKE_ACCOUNT и SNOWFLAKE_DATABASE в web/.env.local.",
            ));
        }
        Ok(json!([{"id":self.config.database,"name":self.config.database,"engine":"snowflake"}]))
    }
    fn execute<'a>(
        &'a self,
        database: String,
        preview: Value,
        parameters: Value,
        limit: usize,
        cancel: CancellationToken,
    ) -> BackendFuture<'a> {
        Box::pin(self.query(database, preview, parameters, limit, cancel))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::{matches, response};
    use http_body_util::BodyExt;
    use hyper::{body::Incoming, service::service_fn, Request};
    use hyper_util::rt::TokioIo;
    use std::{convert::Infallible, sync::Mutex};
    #[derive(Clone)]
    struct Call {
        path: String,
        authorization: String,
        body: Value,
        content_types: usize,
    }
    struct Mock {
        origin: String,
        calls: Arc<Mutex<Vec<Call>>>,
        task: tokio::task::JoinHandle<()>,
    }
    impl Drop for Mock {
        fn drop(&mut self) {
            self.task.abort();
        }
    }
    impl Mock {
        async fn new(
            respond: impl Fn(usize, Call) -> (u16, Value, Duration) + Send + Sync + 'static,
        ) -> Self {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let origin = format!("http://{}", listener.local_addr().unwrap());
            let calls = Arc::new(Mutex::new(Vec::new()));
            let log = calls.clone();
            let respond = Arc::new(respond);
            let task = tokio::spawn(async move {
                while let Ok((socket, _)) = listener.accept().await {
                    let log = log.clone();
                    let respond = respond.clone();
                    tokio::spawn(async move {
                        let service = service_fn(move |request: Request<Incoming>| {
                            let log = log.clone();
                            let respond = respond.clone();
                            async move {
                                let path = request.uri().to_string();
                                let content_types =
                                    request.headers().get_all("content-type").iter().count();
                                let authorization = request
                                    .headers()
                                    .get("authorization")
                                    .unwrap()
                                    .to_str()
                                    .unwrap()
                                    .to_owned();
                                let bytes = request.into_body().collect().await.unwrap().to_bytes();
                                let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                                let call = Call {
                                    path,
                                    authorization,
                                    body,
                                    content_types,
                                };
                                let index = {
                                    let mut log = log.lock().unwrap();
                                    let index = log.len();
                                    log.push(call.clone());
                                    index
                                };
                                let (status, body, delay) = respond(index, call);
                                tokio::time::sleep(delay).await;
                                Ok::<_, Infallible>(response(
                                    status,
                                    "application/json",
                                    body.to_string().into_bytes(),
                                ))
                            }
                        });
                        let _ = hyper::server::conn::http1::Builder::new()
                            .serve_connection(TokioIo::new(socket), service)
                            .await;
                    });
                }
            });
            Self {
                origin,
                calls,
                task,
            }
        }
        fn backend(&self) -> Snowflake {
            let key =
                openssl::pkey::PKey::from_rsa(openssl::rsa::Rsa::generate(2048).unwrap()).unwrap();
            let config = SnowflakeConfig {
                account: "org-account".into(),
                user: "reader".into(),
                database: "DB".into(),
                private_key: String::from_utf8(key.private_key_to_pem_pkcs8().unwrap()).unwrap(),
                ..Default::default()
            };
            Snowflake {
                auth: Auth::new(config.clone()),
                config,
                client: reqwest::Client::new(),
                origin: self.origin.clone(),
                options: Options {
                    delay: Duration::ZERO,
                    poll: Duration::from_millis(1),
                    ..Default::default()
                },
            }
        }
    }
    const HANDLE: &str = "12345678-1234-1234-1234-123456789abc";
    fn preview() -> Value {
        json!({"dialect":"snowflake","sql":"SELECT :amount","parameters":[{"name":"amount","value_type":"Number"}]})
    }
    #[tokio::test]
    async fn retries_with_same_request_id_polls_loads_partitions_and_preserves_precision() {
        let columns = json!([{"name":"id","type":"fixed","scale":0},{"name":"decimal","type":"fixed","scale":2},{"name":"real","type":"real"},{"name":"enabled","type":"boolean"},{"name":"day","type":"date"},{"name":"time","type":"timestamp_tz"}]);
        let mock=Mock::new(move|index,_|{let body=match index{
            0=>json!({}),1=>json!({"statementHandle":HANDLE}),2=>json!({"statementHandle":HANDLE,"code":"391908","resultSetMetaData":{"numRows":3,"rowType":columns,"partitionInfo":[{"rowCount":1},{"rowCount":2}]}}),3=>json!({"data":[["9007199254740993","0.123456789012345678","1.5","true","2026-09-01","2026-09-01T12:34:56.123456789+00:00"]]}),4=>json!({"data":[["42","1.25",null,"0","2026-09-02",null],["43","2.50","2.5","1",null,null]]}),_=>panic!("unexpected request")};(if index==0{503}else if index==1{202}else{200},body,Duration::ZERO)}).await;
        let backend = mock.backend();
        let result = backend
            .query(
                "DB".into(),
                preview(),
                json!({"amount":"1.25"}),
                2,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(result["truncated"], true);
        assert_eq!(result["rowCount"], 2);
        assert_eq!(result["rows"][0][0], "9007199254740993");
        assert_eq!(result["rows"][0][1], "0.123456789012345678");
        assert_eq!(result["rows"][1][0], 42);
        assert_eq!(result["rows"][1][1], 1.25);
        assert_eq!(result["rows"][0][3], true);
        assert_eq!(result["rows"][1][3], false);
        let calls = mock.calls.lock().unwrap();
        assert_eq!(calls.len(), 5);
        assert!(
            calls.iter().all(|call| call.content_types == 1),
            "Snowflake rejects duplicate Content-Type headers"
        );
        assert_eq!(calls[0].body, calls[1].body);
        assert!(calls[0]
            .path
            .starts_with("/api/v2/statements?async=true&requestId="));
        assert_eq!(calls[1].path, format!("{}&retry=true", calls[0].path));
        assert_eq!(
            calls[3].path,
            format!("/api/v2/statements/{HANDLE}?partition=0")
        );
        assert_eq!(
            calls[4].path,
            format!("/api/v2/statements/{HANDLE}?partition=1")
        );
        assert_eq!(
            calls[0].body["statement"],
            "SELECT * FROM (\nSELECT ?\n) AS \"__typeql_preview\" LIMIT 3"
        );
        assert_eq!(
            calls[0].body["bindings"],
            json!({"1":{"type":"REAL","value":"1.25"}})
        );
        assert_eq!(calls[0].body["parameters"]["multi_statement_count"], "1");
    }
    #[tokio::test]
    async fn cancellation_and_deadline_cancel_pending_statement_with_independent_deadline() {
        for timeout in [false, true] {
            let cancel = CancellationToken::new();
            let stop = cancel.clone();
            let mock = Mock::new(move |index, call| {
                if index == 0 {
                    (202, json!({"statementHandle":HANDLE}), Duration::ZERO)
                } else if call.path.ends_with("/cancel") {
                    (200, json!({}), Duration::ZERO)
                } else {
                    // The statement handle is known once polling starts. Cancel here,
                    // without racing a separately scheduled timer against the deadline.
                    if !timeout {
                        stop.cancel();
                    }
                    (
                        202,
                        json!({"statementHandle":HANDLE}),
                        Duration::from_millis(100),
                    )
                }
            })
            .await;
            let mut backend = mock.backend();
            // Key loading and signing are setup, not part of this deadline fixture.
            backend.auth.token().await.unwrap();
            backend.options.query_timeout = Duration::from_millis(if timeout { 35 } else { 1000 });
            let error = backend
                .query("DB".into(), preview(), json!({"amount":1}), 10, cancel)
                .await
                .unwrap_err();
            assert_eq!(error.status, if timeout { 504 } else { 499 });
            assert!(mock
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|c| c.path.ends_with("/cancel")));
        }
    }
    #[tokio::test]
    async fn errors_are_sanitized_and_permanent_failures_are_not_retried() {
        for status in [401, 403, 400, 422] {
            let mock=Mock::new(move|_,call|(status,json!({"message":format!("failure {}",call.authorization.strip_prefix("Bearer ").unwrap())}),Duration::ZERO)).await;
            let backend = mock.backend();
            let error = backend
                .query(
                    "DB".into(),
                    preview(),
                    json!({"amount":1}),
                    10,
                    CancellationToken::new(),
                )
                .await
                .unwrap_err();
            assert_eq!(
                error.status,
                if status == 401 || status == 403 {
                    403
                } else {
                    422
                }
            );
            assert_eq!(mock.calls.lock().unwrap().len(), 1);
            assert!(!matches(r"eyJ[a-zA-Z0-9_\-\.]+", &error.message));
        }
        assert_eq!(retry_after(Some("2")), Duration::from_secs(2));
        assert_eq!(retry_after(Some("garbage")), Duration::ZERO);
    }
    #[tokio::test]
    async fn incomplete_and_invalid_rows_are_rejected() {
        for data in [json!([]), json!([["1", "extra"]])] {
            let mock=Mock::new(move|_,_|(200,json!({"data":data,"resultSetMetaData":{"numRows":1,"rowType":[{"name":"id","type":"fixed"}]}}),Duration::ZERO)).await;
            let backend = mock.backend();
            assert_eq!(
                backend
                    .query(
                        "DB".into(),
                        preview(),
                        json!({"amount":1}),
                        10,
                        CancellationToken::new()
                    )
                    .await
                    .unwrap_err()
                    .status,
                502
            );
        }
    }
}
