use super::{
    auth::Auth, execution::ExecutionLimits, query::bind_parameters, settings::SnowflakeConfig,
    ApiError, ApiResult, BackendFuture, QueryBackend,
};
use serde_json::{json, Value};
use std::{
    future::Future,
    io::Read,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};
use tokio_util::sync::CancellationToken;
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
    statement_timeout_seconds: u64,
    wait_timeout_seconds: u64,
    max_rows: usize,
}
impl Options {
    fn new(limits: &ExecutionLimits) -> Self {
        Self {
            attempts: limits.attempts(),
            delay: Duration::from_millis(500),
            request_timeout: limits.request_timeout(),
            query_timeout: limits.wait_timeout(),
            poll: Duration::from_millis(500),
            statement_timeout_seconds: limits.statement_timeout_seconds.value,
            wait_timeout_seconds: limits.wait_timeout_seconds.value,
            max_rows: limits.max_rows(),
        }
    }
}
/// Prefix of our own wait deadline; Snowflake's statement timeout is reported separately.
const WAIT_EXPIRED: &str = "Истекло время ожидания Snowflake";
struct Operation {
    cancel: CancellationToken,
    deadline: Instant,
    wait_seconds: u64,
}
impl Operation {
    fn expired(&self) -> ApiError {
        ApiError::new(
            504,
            format!(
                "{WAIT_EXPIRED}: превышен лимит ожидания {} с (wait_timeout_seconds)",
                self.wait_seconds
            ),
        )
    }
    fn check(&self) -> ApiResult<()> {
        if self.cancel.is_cancelled() {
            Err(ApiError::new(499, "Запрос отменён"))
        } else if Instant::now() >= self.deadline {
            Err(self.expired())
        } else {
            Ok(())
        }
    }
    async fn wait<T>(&self, future: impl Future<Output = T>) -> ApiResult<T> {
        self.check()?;
        tokio::select! {biased;_ = self.cancel.cancelled()=>Err(ApiError::new(499,"Запрос отменён")),_ = tokio::time::sleep_until(self.deadline.into())=>Err(self.expired()),result=future=>Ok(result)}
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
/// The limit Snowflake names in a 000630 message, e.g. "timeout of 60 second(s)".
fn reported_timeout(message: &str) -> Option<u64> {
    let rest = message.split_once("timeout of ")?.1;
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    rest[digits..]
        .starts_with(" second")
        .then(|| rest[..digits].parse().ok())
        .flatten()
}
fn query_id(handle: &Option<String>) -> Option<&str> {
    handle
        .as_deref()
        .filter(|h| super::matches(r"(?i)^[a-f0-9-]{36}$", h))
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
        "decfloat" => "type/Decimal",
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
        "decfloat" => {
            let digits = text
                .split(['e', 'E'])
                .next()
                .unwrap_or_default()
                .trim_start_matches(['+', '-', '0'])
                .replace('.', "");
            text.parse::<f64>()
                .ok()
                .filter(|n| n.is_finite() && (*n != 0.0 || digits.trim_matches('0').is_empty()))
                .filter(|_| digits.trim_matches('0').len() <= 15)
                .map_or_else(|| value.clone(), |n| json!(n))
        }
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
    pub fn new(config: SnowflakeConfig, limits: &ExecutionLimits) -> ApiResult<Arc<Self>> {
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
            options: Options::new(limits),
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
            // Retries of one submission share its requestId and one retry flag.
            if attempt == 2 && body.is_some() && url.path() == "/api/v2/statements" {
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
                    // 408 is Snowflake's final QueryStatus for a cancelled statement, not a
                    // transport failure: retrying the same requestId returns it again.
                    if [429, 500, 502, 503, 504].contains(&status) {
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
                    if !(200..300).contains(&status) && ![400, 408, 422].contains(&status) {
                        return Ok((status, Value::Null));
                    }
                    let encoding = response.headers().get(reqwest::header::CONTENT_ENCODING).cloned();
                    let content_type = response.headers().get(reqwest::header::CONTENT_TYPE).cloned();
                    let bytes = response
                        .bytes()
                        .await
                        .map_err(|e| (e.is_body(), "network".to_owned(), Duration::ZERO))?;
                    let gzip = encoding
                        .as_ref()
                        .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"gzip"));
                    let data = if gzip {
                        let mut decoded = Vec::new();
                        flate2::read::MultiGzDecoder::new(bytes.as_ref())
                            .read_to_end(&mut decoded)
                            .ok()
                            .and_then(|_| serde_json::from_slice::<Value>(&decoded).ok())
                    } else {
                        serde_json::from_slice::<Value>(&bytes).ok()
                    };
                    let data = match data {
                        Some(data) => data,
                        None => {
                            eprintln!(
                                "typeql-snowflake: invalid response HTTP {status} Content-Encoding={encoding:?} Content-Type={content_type:?} body_bytes={}",
                                bytes.len()
                            );
                            // A final failure keeps its status even without a JSON body
                            // (for example from a proxy); the status alone selects the answer.
                            if [400, 408, 422].contains(&status) {
                                Value::Null
                            } else {
                                return Err((false, "invalid JSON".into(), Duration::ZERO));
                            }
                        }
                    };
                    Ok((status, data))
                }))
                .await?;
            let failure = match response {
                Ok(Ok((status, data))) => {
                    if status == 401 || status == 403 {
                        return Err(ApiError::new(403,format!("Snowflake вернул HTTP {status}. Проверьте ключ, пользователя и роль.")));
                    }
                    if [400, 408, 422].contains(&status) {
                        let mut data = data;
                        if let Some(message) = data["message"].as_str() {
                            data["message"] = json!(message
                                .replace(&token, "[redacted]")
                                .chars()
                                .take(2000)
                                .collect::<String>());
                        }
                        return Ok((status, data));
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
                let mut message = "Не удалось получить корректный ответ Snowflake".to_owned();
                if failure.1 == "invalid JSON" {
                    if let Some((_, partition)) =
                        url.query_pairs().find(|(key, _)| key == "partition")
                    {
                        message.push_str(&format!(" для партиции {partition}"));
                    }
                }
                return Err(ApiError::new(502, message));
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
                wait_seconds: 5,
            };
            let _ = self
                .request(&format!("{path}/cancel"), Some(json!({})), &operation, 1)
                .await;
        }
    }
    /// Snowflake's final failure answers (QueryStatus 408, QueryFailureStatus 400/422).
    fn answer(
        &self,
        response: (u16, Value),
        handle: &mut Option<String>,
    ) -> ApiResult<(u16, Value)> {
        if let Some(statement) = response.1["statementHandle"].as_str() {
            *handle = Some(statement.to_owned());
        }
        let (status, data) = response;
        if ![400, 408, 422].contains(&status) {
            return Ok((status, data));
        }
        let query_id = query_id(handle);
        if status == 408 || data["code"] == "000630" {
            let configured = self.options.statement_timeout_seconds;
            let message = match data["message"].as_str().and_then(reported_timeout) {
                Some(fired) if fired != configured => format!("Snowflake отменил запрос: превышен лимит выполнения {fired} с, заданный в Snowflake (склад или сессия); statement_timeout_seconds = {configured}"),
                _ => format!("Snowflake отменил запрос: превышен лимит выполнения {configured} с (statement_timeout_seconds)"),
            };
            return Err(ApiError::new(
                504,
                match query_id {
                    Some(id) => format!("{message}, query_id {id}"),
                    None => message,
                },
            ));
        }
        let message = data["message"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Snowflake отклонил SQL: HTTP {status}"));
        Err(ApiError::new(
            422,
            match query_id {
                Some(id) => format!("{message} (query_id {id})"),
                None => message,
            },
        ))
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
        if !(1..=self.options.max_rows).contains(&limit) {
            return Err(ApiError::new(
                400,
                format!("Лимит должен быть от 1 до {} строк", self.options.max_rows),
            ));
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
        self.statement(&query, bound.bindings, Some(limit), cancel)
            .await
    }

    /// Only the consumer's refresh executor uses this path. Keep the SQL API
    /// wire representation (including decimal strings and SQL NULL) intact.
    pub(crate) async fn refresh_statement(
        &self,
        sql: &str,
        counters: Option<&[String]>,
    ) -> ApiResult<Vec<Vec<Option<String>>>> {
        let rows = self
            .checked_statement(sql, json!({}), None, CancellationToken::new(), counters)
            .await?;
        serde_json::from_value(rows)
            .map_err(|_| ApiError::new(502, "invalid Snowflake SQL API metadata"))
    }

    async fn statement(
        &self,
        query: &str,
        bindings: Value,
        preview: Option<usize>,
        cancel: CancellationToken,
    ) -> ApiResult<Value> {
        self.checked_statement(query, bindings, preview, cancel, None)
            .await
    }

    async fn checked_statement(
        &self,
        query: &str,
        bindings: Value,
        preview: Option<usize>,
        cancel: CancellationToken,
        counters: Option<&[String]>,
    ) -> ApiResult<Value> {
        let database = &self.config.database;
        let row_bound = preview.map_or(usize::MAX, |limit| limit + 1);
        let operation = Operation {
            cancel,
            deadline: Instant::now() + self.options.query_timeout,
            wait_seconds: self.options.wait_timeout_seconds,
        };
        let started = Instant::now();
        let mut handle = None;
        let mut finished = false;
        let result = async {
            let mut body = json!({
                "statement": query,
                "bindings": bindings,
                "timeout": self.options.statement_timeout_seconds,
                "database": database,
                "parameters": {
                    "MULTI_STATEMENT_COUNT": "1",
                    "query_tag": if preview.is_some() { "typeql-explorer" } else { "typeql-refresh" },
                    "timezone": "UTC",
                    "date_output_format": "YYYY-MM-DD",
                    "time_output_format": "HH24:MI:SS.FF9",
                    "timestamp_ntz_output_format": "YYYY-MM-DD\"T\"HH24:MI:SS.FF9\"Z\"",
                    "timestamp_ltz_output_format": "YYYY-MM-DD\"T\"HH24:MI:SS.FF9TZH:TZM",
                    "timestamp_tz_output_format": "YYYY-MM-DD\"T\"HH24:MI:SS.FF9TZH:TZM"
                }
            });
            // Snowflake SQL API requires a multi-statement submission for
            // temporary tables and explicit transactions. Pin identifier
            // resolution in this same request. Bindings are unsupported here.
            let block = preview.is_none() && query.trim_start().starts_with("EXECUTE IMMEDIATE ");
            if block {
                body["statement"] = json!(format!(
                    "ALTER SESSION SET QUOTED_IDENTIFIERS_IGNORE_CASE=FALSE;\n{query}"
                ));
                body["parameters"]["MULTI_STATEMENT_COUNT"] = json!("2");
                body.as_object_mut().unwrap().remove("bindings");
            }
            for (key, value) in [
                ("schema", &self.config.schema),
                ("warehouse", &self.config.warehouse),
                ("role", &self.config.role),
            ] {
                if !value.is_empty() { body[key] = json!(value); }
            }
            let path = format!("/api/v2/statements?async=true&requestId={}", uuid::Uuid::new_v4());
            let response = self.request(&path, Some(body), &operation, self.options.attempts).await?;
            // A failure answer is final: the statement is not running and needs no /cancel.
            let answer = |response, handle: &mut Option<String>, finished: &mut bool| {
                let result = self.answer(response, handle);
                *finished |= result.is_err();
                result
            };
            let mut response = answer(response, &mut handle, &mut finished)?;
            let mut fetch_block = block;
            while response.0 == 202 || fetch_block {
                if response.0 != 202 {
                    let Some([first, last]) = response.1["statementHandles"].as_array().map(Vec::as_slice) else {
                        return Err(ApiError::new(502, "missing Snowflake statement handles"));
                    };
                    statement_path(first.as_str())?;
                    statement_path(last.as_str())?;
                    if first == last {
                        return Err(ApiError::new(502, "duplicate Snowflake statement handles"));
                    }
                    handle = last.as_str().map(str::to_owned);
                    fetch_block = false;
                } else {
                    operation.pause(self.options.poll).await?;
                }
                let path = statement_path(handle.as_deref())?;
                let next = self.request(&path, None, &operation, self.options.attempts).await?;
                response = answer(next, &mut handle, &mut finished)?;
            }
            finished = true;
            let metadata = response.1["resultSetMetaData"].clone();
            let columns = metadata["rowType"].as_array()
                .ok_or_else(|| ApiError::new(502, "Snowflake вернул ответ без описания таблицы"))?;
            let count = metadata["numRows"].as_u64().filter(|n| *n <= 9007199254740991)
                .ok_or_else(|| ApiError::new(502, "Snowflake вернул ответ без описания таблицы"))? as usize;
            if let Some(expected) = counters {
                if count != 1 || columns.len() != expected.len()
                    || columns.iter().zip(expected).any(|(actual, name)| {
                        actual["name"].as_str() != Some(name.as_str())
                            || actual["type"] != "fixed"
                            || actual["scale"].as_u64() != Some(0)
                    })
                {
                    return Err(ApiError::new(502, "invalid Snowflake counter metadata"));
                }
            }
            let mut rows = Vec::new();
            // Large cells may cause the initial response to omit partition zero.
            if response.1["code"] == "391908" {
                let path = format!("{}?partition=0", statement_path(handle.as_deref())?);
                let next = self.request(&path, None, &operation, self.options.attempts).await?;
                response = answer(next, &mut handle, &mut finished)?;
            }
            append_rows(&mut rows, &response.1, columns.len(), row_bound)?;
            let partitions = metadata["partitionInfo"].as_array().map_or(1, Vec::len);
            for partition in 1..partitions {
                if rows.len() >= count.min(row_bound) { break; }
                let path = format!("{}?partition={partition}", statement_path(handle.as_deref())?);
                let next = self.request(&path, None, &operation, self.options.attempts).await?;
                let next = answer(next, &mut handle, &mut finished)?;
                append_rows(&mut rows, &next.1, columns.len(), row_bound)?;
            }
            operation.check()?;
            if rows.len() < count.min(row_bound) || (preview.is_none() && rows.len() != count) {
                return Err(ApiError::new(502, "Snowflake вернул неполный результат"));
            }
            let Some(limit) = preview else {
                return Ok(Value::Array(rows));
            };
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
            if let Some(handle) = &handle {
                self.cancel(handle).await;
            }
        }
        if preview.is_none() {
            if let Some(id) = query_id(&handle) {
                eprintln!("typeql-refresh-snowflake: query_id={id}");
            }
        }
        // Every execution error after Snowflake accepted the statement names its query.
        result.map_err(|error| match query_id(&handle) {
            Some(id) if error.status != 499 && !error.message.contains("query_id") => {
                let message = if error.message.starts_with(WAIT_EXPIRED) {
                    format!("{}, query_id {id}", error.message)
                } else {
                    format!("{} (query_id {id})", error.message)
                };
                ApiError::new(error.status, message)
            }
            _ => error,
        })
    }
}
impl QueryBackend for Snowflake {
    fn active_release<'a>(
        &'a self,
        scope: &'a typeql_protocol::refresh::AccessScope,
        cancel: CancellationToken,
    ) -> BackendFuture<'a> {
        Box::pin(async move {
            let invalid = || {
                ApiError::new(
                    503,
                    "Нет активного релиза для настроенной области Snowflake",
                )
            };
            if self.config.database.is_empty()
                || self.config.schema.is_empty()
                || self.config.role != scope.role
            {
                return Err(invalid());
            }
            let setting = self
                .statement(
                    "SHOW PARAMETERS LIKE 'QUOTED_IDENTIFIERS_IGNORE_CASE' IN SESSION",
                    json!({}),
                    None,
                    cancel.clone(),
                )
                .await?;
            if !matches!(setting.as_array().map(Vec::as_slice), Some([row])
                if row[0] == "QUOTED_IDENTIFIERS_IGNORE_CASE"
                    && row[1].as_str().is_some_and(|value| value.eq_ignore_ascii_case("false")))
            {
                return Err(ApiError::new(
                    503,
                    "Snowflake requires QUOTED_IDENTIFIERS_IGNORE_CASE=FALSE",
                ));
            }
            let rows = self.statement(
                "SELECT RELEASE, MANIFEST, CURRENT_DATABASE(), CURRENT_SCHEMA(), CURRENT_ROLE() \
                 FROM TQ_SERVER_RELEASES JOIN TQ_SERVER_ACTIVE USING (RELEASE) \
                 WHERE SCOPE = ? AND PROFILE = 'snowflake' LIMIT 2",
                json!({"1":{"type":"TEXT","value":serde_json::to_string(scope).map_err(ApiError::internal)?}}),
                None, cancel,
            ).await?;
            let [row] = rows.as_array().ok_or_else(invalid)?.as_slice() else {
                return Err(invalid());
            };
            if row[2] != self.config.database
                || row[3] != self.config.schema
                || row[4] != scope.role
            {
                return Err(invalid());
            }
            let manifest: Value = serde_json::from_str(row[1].as_str().ok_or_else(invalid)?)
                .map_err(|_| invalid())?;
            if row[0] != manifest["release"] {
                return Err(invalid());
            }
            Ok(manifest)
        })
    }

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
    use std::{convert::Infallible, io::Write, sync::Mutex};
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
                                // `{"raw": text}` answers with that text, not JSON.
                                let gzip = body.get("gzip");
                                let bytes = match body.get("raw").and_then(Value::as_str) {
                                    Some(raw) => raw.as_bytes().to_vec(),
                                    None => body.to_string().into_bytes(),
                                };
                                let mut answer = if let Some(body) = gzip {
                                    let mut encoder = flate2::write::GzEncoder::new(
                                        Vec::new(),
                                        flate2::Compression::default(),
                                    );
                                    encoder.write_all(body.to_string().as_bytes()).unwrap();
                                    response(status, "application/json", encoder.finish().unwrap())
                                } else {
                                    response(status, "application/json", bytes)
                                };
                                if gzip.is_some() || body.get("invalid_gzip").is_some() {
                                    answer
                                        .headers_mut()
                                        .insert("content-encoding", "gzip".parse().unwrap());
                                }
                                Ok::<_, Infallible>(answer)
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
            self.backend_with(&ExecutionLimits::default())
        }
        /// Limits as resolved from settings; only retry backoff and polling are shortened.
        fn backend_with(&self, limits: &ExecutionLimits) -> Snowflake {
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
                    ..Options::new(limits)
                },
            }
        }
    }
    const HANDLE: &str = "12345678-1234-1234-1234-123456789abc";
    #[tokio::test]
    async fn data_tests_require_one_exact_row_of_integer_counters() {
        let column = |name| json!({"name":name,"type":"fixed","scale":0});
        for (columns, count, valid) in [
            (json!([column("C0"), column("C1")]), 1, true),
            (json!([column("C0"), column("C1")]), 2, false),
            (json!([column("C1"), column("C0")]), 1, false),
            (json!([column("C0"), column("C0")]), 1, false),
            (json!([column("C0"), column("C1"), column("C2")]), 1, false),
            (
                json!([column("C0"),{"name":"C1","type":"text","scale":0}]),
                1,
                false,
            ),
            (
                json!([column("C0"),{"name":"C1","type":"fixed","scale":2}]),
                1,
                false,
            ),
        ] {
            let mock = Mock::new(move |_, _| {
                (
                    200,
                    json!({
                        "data":[["0","1"]],
                        "resultSetMetaData":{"numRows":count,"rowType":columns}
                    }),
                    Duration::ZERO,
                )
            })
            .await;
            let result = mock
                .backend()
                .refresh_statement("SELECT 0 AS C0, 1 AS C1", Some(&["C0".into(), "C1".into()]))
                .await;
            assert_eq!(result.is_ok(), valid);
        }
    }

    #[tokio::test]
    async fn refresh_block_fetches_the_last_statement_of_one_submission() {
        const FIRST: &str = "a2345678-1234-1234-1234-123456789abc";
        const LAST: &str = "b2345678-1234-1234-1234-123456789abc";
        let mock = Mock::new(move |i, call| {
            let (status, body) = match i {
                0 => {
                    assert_eq!(call.body["parameters"]["MULTI_STATEMENT_COUNT"], "2");
                    assert!(call.body.get("bindings").is_none());
                    assert_eq!(call.body["statement"],
                        "ALTER SESSION SET QUOTED_IDENTIFIERS_IGNORE_CASE=FALSE;\nEXECUTE IMMEDIATE 'BEGIN RETURN 1; END;'");
                    (202, json!({"statementHandle":HANDLE}))
                }
                1 => {
                    assert!(call.path.ends_with(HANDLE));
                    (200, json!({"statementHandle":HANDLE,"statementHandles":[FIRST,LAST]}))
                }
                2 => {
                    assert!(call.path.ends_with(LAST));
                    (200, json!({"statementHandle":LAST,"resultSetMetaData":{
                        "numRows":1,"rowType":[{"type":"fixed"}]},"data":[["1"]]}))
                }
                _ => panic!("unexpected statement submission"),
            };
            (status,body,Duration::ZERO)
        }).await;
        let rows = mock
            .backend()
            .refresh_statement("EXECUTE IMMEDIATE 'BEGIN RETURN 1; END;'", None)
            .await
            .unwrap();
        assert_eq!(rows, vec![vec![Some("1".into())]]);
    }
    #[tokio::test]
    async fn refresh_keeps_sql_and_all_wire_values_across_partitions() {
        let mock = Mock::new(move |i, call| {
            let body = if i == 0 {
                assert_eq!(call.body["statement"], "SELECT value FROM test");
                assert_eq!(call.body["parameters"]["MULTI_STATEMENT_COUNT"], "1");
                assert_eq!(call.body["parameters"]["query_tag"], "typeql-refresh");
                json!({"statementHandle": HANDLE,
                    "resultSetMetaData": {"numRows": 3,
                    "rowType": [{"type":"decfloat"}],
                    "partitionInfo":[{"rowCount":1},{"rowCount":2}]},
                    "data":[["9007199254740993"]]})
            } else {
                assert!(call.path.ends_with("?partition=1"));
                json!({"data":[["10000000000000000000000000000000000001"],[null]]})
            };
            (200, body, Duration::ZERO)
        })
        .await;
        let mut backend = mock.backend();
        backend.options.max_rows = 1;
        let rows = backend
            .refresh_statement("SELECT value FROM test", None)
            .await
            .unwrap();
        assert_eq!(
            rows,
            vec![
                vec![Some("9007199254740993".into())],
                vec![Some("10000000000000000000000000000000000001".into())],
                vec![None]
            ]
        );
    }
    fn preview() -> Value {
        json!({"dialect":"snowflake","sql":"SELECT :amount","parameters":[{"name":"amount","value_type":"Number"}]})
    }
    #[tokio::test]
    async fn retries_with_same_request_id_polls_loads_partitions_and_preserves_precision() {
        let columns = json!([{"name":"id","type":"fixed","scale":0},{"name":"decimal","type":"fixed","scale":2},{"name":"real","type":"real"},{"name":"enabled","type":"boolean"},{"name":"day","type":"date"},{"name":"time","type":"timestamp_tz"}]);
        let mock = Mock::new(move |index, _| {
            let (status, body) = match index {
                0 => (503, json!({})),
                1 => (202, json!({"statementHandle": HANDLE})),
                2 => (
                    200,
                    json!({
                        "statementHandle": HANDLE, "code": "391908",
                        "resultSetMetaData": {
                            "numRows": 3, "rowType": columns,
                            "partitionInfo": [{"rowCount": 1}, {"rowCount": 2}]
                        }
                    }),
                ),
                3 => (
                    200,
                    json!({"data": [[
                        "9007199254740993", "0.123456789012345678", "1.5", "true",
                        "2026-09-01", "2026-09-01T12:34:56.123456789+00:00"
                    ]]}),
                ),
                4 => (
                    200,
                    json!({"gzip": {"data": [
                        ["42", "1.25", null, "0", "2026-09-02", null],
                        ["43", "2.50", "2.5", "1", null, null]
                    ]}}),
                ),
                _ => panic!("unexpected request"),
            };
            (status, body, Duration::ZERO)
        })
        .await;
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
        assert_eq!(calls[0].body["parameters"]["MULTI_STATEMENT_COUNT"], "1");
        assert_eq!(calls[0].body["parameters"]["timezone"], "UTC");
        assert_eq!(
            calls[0].body["parameters"]["timestamp_ntz_output_format"],
            "YYYY-MM-DD\"T\"HH24:MI:SS.FF9\"Z\""
        );
    }
    #[tokio::test]
    async fn malformed_response_names_the_requested_partition() {
        for partition in [0, 1] {
            let mock = Mock::new(move |index, call| {
                let body = match index {
                    0 => {
                        let mut result = json!({
                            "statementHandle": HANDLE,
                            "resultSetMetaData": {
                                "numRows": 2,
                                "rowType": [{"name": "id", "type": "fixed", "scale": 0}],
                                "partitionInfo": [{"rowCount": 1}, {"rowCount": 1}]
                            }
                        });
                        if partition == 0 {
                            result["code"] = json!("391908");
                        } else {
                            result["data"] = json!([["1"]]);
                        }
                        result
                    }
                    1 => {
                        assert_eq!(
                            call.path,
                            format!("/api/v2/statements/{HANDLE}?partition={partition}")
                        );
                        json!({"raw": "broken gzip", "invalid_gzip": true})
                    }
                    _ => panic!("unexpected request"),
                };
                (200, body, Duration::ZERO)
            })
            .await;
            let error = mock
                .backend()
                .query(
                    "DB".into(),
                    preview(),
                    json!({"amount": "1"}),
                    2,
                    CancellationToken::new(),
                )
                .await
                .unwrap_err();
            assert_eq!(error.status, 502);
            assert_eq!(
                error.message,
                format!("Не удалось получить корректный ответ Snowflake для партиции {partition} (query_id {HANDLE})")
            );
            assert_eq!(mock.calls.lock().unwrap().len(), 2);
        }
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
    const CANCELED_120: &str =
        "Statement reached its statement or warehouse timeout of 120 second(s) and was canceled.";
    async fn failure(
        respond: impl Fn(usize, Call) -> (u16, Value, Duration) + Send + Sync + 'static,
    ) -> (ApiError, Vec<Call>) {
        let mock = Mock::new(respond).await;
        let error = mock
            .backend()
            .query(
                "DB".into(),
                preview(),
                json!({"amount":1}),
                10,
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        let calls = mock.calls.lock().unwrap().clone();
        (error, calls)
    }
    #[tokio::test]
    async fn timeout_408_is_final_on_poll_and_on_submit() {
        let (error, calls) = failure(|index, _| match index {
            0 => (202, json!({"statementHandle":HANDLE}), Duration::ZERO),
            _ => (
                408,
                json!({"code":"000630","message":CANCELED_120,"statementHandle":HANDLE}),
                Duration::ZERO,
            ),
        })
        .await;
        assert_eq!(error.status, 504);
        assert_eq!(
            error.message,
            format!("Snowflake отменил запрос: превышен лимит выполнения 120 с (statement_timeout_seconds), query_id {HANDLE}")
        );
        assert_eq!(calls.len(), 2, "408 is not retried and not cancelled");
        assert!(calls.iter().all(|call| !call.path.ends_with("/cancel")));
        assert_eq!(calls[1].path, format!("/api/v2/statements/{HANDLE}"));
        let (error, calls) = failure(|_, _| {
            (
                408,
                json!({"code":"000630","message":CANCELED_120,"statementHandle":HANDLE}),
                Duration::ZERO,
            )
        })
        .await;
        assert_eq!(error.status, 504);
        assert_eq!(
            error.message,
            format!("Snowflake отменил запрос: превышен лимит выполнения 120 с (statement_timeout_seconds), query_id {HANDLE}")
        );
        assert_eq!(calls.len(), 1);
        assert!(!calls[0].path.contains("retry=true"));
    }
    #[tokio::test]
    async fn final_failures_without_a_json_body_keep_their_status_message() {
        let (error, calls) = failure(|index, _| match index {
            0 => (202, json!({"statementHandle":HANDLE}), Duration::ZERO),
            _ => (
                408,
                json!({"raw":"<html>Request Timeout</html>"}),
                Duration::ZERO,
            ),
        })
        .await;
        assert_eq!(
            (error.status, error.message),
            (
                504,
                format!("Snowflake отменил запрос: превышен лимит выполнения 120 с (statement_timeout_seconds), query_id {HANDLE}")
            )
        );
        assert_eq!(calls.len(), 2);
        for status in [400, 422] {
            let (error, calls) =
                failure(move |_, _| (status, json!({"raw":"Bad Request"}), Duration::ZERO)).await;
            assert_eq!(
                (error.status, error.message),
                (422, format!("Snowflake отклонил SQL: HTTP {status}"))
            );
            assert_eq!(calls.len(), 1);
        }
    }
    #[tokio::test]
    async fn retry_flag_is_added_once_to_a_repeated_submission() {
        let (error, calls) = failure(|_, _| (503, json!({}), Duration::ZERO)).await;
        assert_eq!(
            error.message,
            "Snowflake не ответил после 3 попыток (HTTP 503). Попробуйте выполнить запрос ещё раз."
        );
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[1].path, format!("{}&retry=true", calls[0].path));
        assert_eq!(calls[2].path, calls[1].path);
    }
    #[tokio::test]
    async fn failure_000630_on_poll_is_a_statement_timeout_and_other_failures_name_the_query() {
        let (error, calls) = failure(|index, _| match index {
            0 => (202, json!({"statementHandle":HANDLE}), Duration::ZERO),
            _ => (
                422,
                json!({"code":"000630","message":CANCELED_120,"statementHandle":HANDLE}),
                Duration::ZERO,
            ),
        })
        .await;
        assert_eq!(error.status, 504);
        assert_eq!(
            error.message,
            format!("Snowflake отменил запрос: превышен лимит выполнения 120 с (statement_timeout_seconds), query_id {HANDLE}")
        );
        assert_eq!(calls.len(), 2);
        let (error, calls) = failure(|index, _| match index {
            0 => (202, json!({"statementHandle":HANDLE}), Duration::ZERO),
            _ => (
                422,
                json!({"code":"002003","message":"Object 'T' does not exist.","statementHandle":HANDLE}),
                Duration::ZERO,
            ),
        })
        .await;
        assert_eq!(error.status, 422);
        assert_eq!(
            error.message,
            format!("Object 'T' does not exist. (query_id {HANDLE})")
        );
        assert_eq!(calls.len(), 2);
    }
    #[tokio::test]
    async fn warehouse_limit_names_snowflake_setting_and_configured_statement_limit() {
        let (error, calls) = failure(|index, _| match index {
            0 => (202, json!({"statementHandle":HANDLE}), Duration::ZERO),
            _ => (
                422,
                json!({"code":"000630","message":"Statement reached its statement or warehouse timeout of 60 second(s) and was canceled.","statementHandle":HANDLE}),
                Duration::ZERO,
            ),
        })
        .await;
        assert_eq!(error.status, 504);
        assert_eq!(
            error.message,
            format!("Snowflake отменил запрос: превышен лимит выполнения 60 с, заданный в Snowflake (склад или сессия); statement_timeout_seconds = 120, query_id {HANDLE}")
        );
        assert_eq!(calls.len(), 2);
    }
    fn limits(values: &[(&str, &str)]) -> ExecutionLimits {
        let environment = values
            .iter()
            .map(|(k, v)| ((*k).to_owned(), ((*v).to_owned(), "environment")))
            .collect();
        ExecutionLimits::resolve(None, &environment).unwrap()
    }
    #[tokio::test]
    async fn statement_wait_and_request_limits_come_from_settings() {
        let limits = limits(&[
            ("SNOWFLAKE_STATEMENT_TIMEOUT_SECONDS", "1"),
            ("SNOWFLAKE_REQUEST_TIMEOUT_SECONDS", "1"),
            ("SNOWFLAKE_WAIT_TIMEOUT_SECONDS", "7"),
            ("SNOWFLAKE_ATTEMPTS", "2"),
            ("SNOWFLAKE_MAX_ROWS", "10"),
        ]);
        // Our own wait deadline fires while Snowflake still reports a running statement.
        let mock = Mock::new(|index, call| {
            if index == 0 {
                (202, json!({"statementHandle":HANDLE}), Duration::ZERO)
            } else if call.path.ends_with("/cancel") {
                (200, json!({}), Duration::ZERO)
            } else {
                (202, json!({"statementHandle":HANDLE}), Duration::ZERO)
            }
        })
        .await;
        let mut backend = mock.backend_with(&limits);
        backend.options.poll = Duration::from_millis(100);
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
        assert_eq!(error.status, 504);
        assert_eq!(
            error.message,
            format!("Истекло время ожидания Snowflake: превышен лимит ожидания 7 с (wait_timeout_seconds), query_id {HANDLE}")
        );
        {
            let calls = mock.calls.lock().unwrap();
            assert_eq!(calls[0].body["timeout"], 1);
            assert!(calls
                .last()
                .unwrap()
                .path
                .ends_with(&format!("{HANDLE}/cancel")));
        }
        let error = backend
            .query(
                "DB".into(),
                preview(),
                json!({"amount":1}),
                11,
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert_eq!(
            (error.status, error.message.as_str()),
            (400, "Лимит должен быть от 1 до 10 строк")
        );
        // A request slower than request_timeout_seconds is retried attempts times.
        let mock = Mock::new(|_, _| {
            (
                202,
                json!({"statementHandle":HANDLE}),
                Duration::from_millis(1500),
            )
        })
        .await;
        let error = mock
            .backend_with(&limits)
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
            (error.status, error.message.as_str()),
            (
                502,
                "Snowflake не ответил после 2 попыток (timeout). Попробуйте выполнить запрос ещё раз."
            )
        );
        assert_eq!(mock.calls.lock().unwrap().len(), 2);
    }
    #[tokio::test]
    async fn retry_exhaustion_after_submission_names_the_query() {
        let (error, calls) = failure(|index, _| match index {
            0 => (202, json!({"statementHandle":HANDLE}), Duration::ZERO),
            _ => (503, json!({}), Duration::ZERO),
        })
        .await;
        assert_eq!(
            (error.status, error.message),
            (
                502,
                format!("Snowflake не ответил после 3 попыток (HTTP 503). Попробуйте выполнить запрос ещё раз. (query_id {HANDLE})")
            )
        );
        // Transport failures do not prove the statement stopped: it is cancelled.
        assert!(calls.last().unwrap().path.ends_with("/cancel"));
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
