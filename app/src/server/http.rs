use super::{queue::Queue, snowflake, start, Config, Journal, Result};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    body::Incoming,
    header::{HeaderMap, HeaderValue, AUTHORIZATION, LOCATION, RETRY_AFTER},
    server::conn::http1,
    service::service_fn,
    Method, Request, Response, StatusCode,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::convert::Infallible;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpListener,
    sync::{watch, Semaphore},
};
use typeql_protocol::refresh::SchemaProfile;

/// The publisher parses the canonical request exactly once and checks
/// source membership before resolving any physical addresses.
pub trait BatchPublisher: Send + Sync + 'static {
    fn publish(&self, sources: &[String], body: &[u8]) -> (u16, Value);

    /// For an interrupted synchronous correction, check the actual receipt
    /// without attempting to publish the predecessor's former draft.
    fn confirmed(&self, _source: &str, _generation: &str, _batch: u64) -> bool {
        false
    }

    /// Snowflake attempts carry a private operation guard. This is separate
    /// from the loader body and is never supplied by an HTTP client.
    fn publish_claimed(
        &self,
        _sources: &[String],
        _body: &[u8],
        _id: &str,
        _token: &str,
    ) -> (u16, Value) {
        (503, json!({"status":"unavailable"}))
    }

    fn preflight(&self, _sources: &[String], _body: &[u8], _enqueue: bool) -> Option<(u16, Value)> {
        None
    }
}

/// The optional asynchronous form of the same v1 publication, kept by the
/// shared queue. `create` answers once an operation is durably confirmed or
/// already decided; `get` answers as soon as its outcome is known, otherwise
/// after `wait` seconds with the pending state. Both answer with v1 statuses
/// and bodies; a pending `202` carries `status` and `operation_id`.
trait Operations: Send + Sync + 'static {
    fn unfinished(&self, _sources: &[String], _body: &[u8]) -> Result<bool> {
        Ok(false)
    }
    fn published(&self) {}
    fn create<P: BatchPublisher>(
        &self,
        publisher: Arc<P>,
        sources: &[String],
        body: &[u8],
    ) -> impl Future<Output = (u16, Value)> + Send;
    fn get(
        &self,
        sources: &[String],
        id: &str,
        wait: u64,
    ) -> impl Future<Output = (u16, Value)> + Send;
}

impl Operations for Queue {
    fn unfinished(&self, sources: &[String], body: &[u8]) -> Result<bool> {
        Queue::unfinished(self, sources, body)
    }
    fn published(&self) {
        self.wake_after_sync();
    }
    fn create<P: BatchPublisher>(
        &self,
        publisher: Arc<P>,
        sources: &[String],
        body: &[u8],
    ) -> impl Future<Output = (u16, Value)> + Send {
        self.submit(publisher, sources, body)
    }

    fn get(
        &self,
        sources: &[String],
        id: &str,
        wait: u64,
    ) -> impl Future<Output = (u16, Value)> + Send {
        self.poll(sources, id, wait)
    }
}

type Credentials = Vec<([u8; 32], Vec<String>)>;

pub(super) fn credentials(config: &Config) -> Result<Credentials> {
    let mut tokens = Credentials::new();
    for loader in &config.loaders {
        let value = std::env::var(&loader.token_env).map_err(|_| "server: missing loader token")?;
        if value.len() < 32 || !value.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(
                "server: expected a loader token of at least 32 visible ASCII bytes".into(),
            );
        }
        let hash = Sha256::digest(value.as_bytes()).into();
        if tokens.iter().any(|(token, _)| token == &hash) {
            return Err("server: duplicate loader token".into());
        }
        tokens.push((hash, loader.sources.clone()));
    }
    Ok(tokens)
}

/// Connection slots of the listener.
const CONNECTIONS: usize = 64;
/// Long polls hold at most a quarter of the slots, so waiting loaders cannot
/// take the slots that status checks and publications need.
const WAITERS: usize = CONNECTIONS / 4;
/// The longest wait of one poll, in seconds.
const MAX_WAIT: u64 = 20;
const OPERATIONS: &str = "/api/v1/operations/";

struct Http<P, Q = Queue> {
    tokens: Credentials,
    publisher: Arc<P>,
    /// One queue shared by every connection.
    operations: Q,
    /// Permits of long polls, see `WAITERS`.
    waiters: Semaphore,
    state: watch::Receiver<Option<(Instant, Value)>>,
}

type Reply = Response<Full<Bytes>>;

fn reply(code: u16, value: Value) -> Reply {
    let mut builder = Response::builder();
    if let Some(seconds) = value["retry_after_seconds"].as_u64() {
        builder = builder.header(RETRY_AFTER, seconds.to_string());
    }
    builder
        .status(StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
        .header("Content-Type", "application/json")
        .header("Cache-Control", "no-store")
        .body(Full::new(Bytes::from(value.to_string())))
        .unwrap()
}

fn unavailable() -> Reply {
    reply(503, json!({"status":"unavailable"}))
}

/// Exactly 32 lowercase hexadecimal digits.
fn is_operation_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The only query of a poll is `wait=N` with N written as a plain integer in
/// `0..=MAX_WAIT`; without a query the poll answers at once.
fn wait(query: Option<&str>) -> Option<u64> {
    let Some(query) = query else {
        return Some(0);
    };
    let digits = query.strip_prefix("wait=")?;
    match digits.as_bytes() {
        [b'0'..=b'9'] | [b'1'..=b'9', b'0'..=b'9'] => {
            digits.parse().ok().filter(|wait| *wait <= MAX_WAIT)
        }
        _ => None,
    }
}

/// `respond-async` among the preferences of any `Prefer` field (RFC 7240),
/// compared without regard to case.
fn prefers_async(headers: &HeaderMap) -> bool {
    headers
        .get_all("prefer")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|preference| preference.split([';', '=']).next())
        .any(|token| token.trim().eq_ignore_ascii_case("respond-async"))
}

/// Shapes an answer of the queue. Final answers keep the status and body of
/// the synchronous v1 contract. A pending one gets the canonical `Location`
/// and `Retry-After`, built only from a validated identifier that matches the
/// polled one; anything else is withheld instead of reaching a header.
fn operation_reply(code: u16, body: Value, polled: Option<&str>) -> Reply {
    if code == 200 || (400..600).contains(&code) {
        return reply(code, body);
    }
    let pending = matches!(body["status"].as_str(), Some("queued" | "checking"));
    let location = body["operation_id"]
        .as_str()
        .filter(|id| is_operation_id(id) && polled.is_none_or(|path| path == *id))
        .and_then(|id| HeaderValue::from_str(&format!("{OPERATIONS}{id}")).ok());
    match location {
        Some(location) if code == 202 && pending => {
            let mut response = reply(202, body);
            let headers = response.headers_mut();
            headers.insert(LOCATION, location);
            headers.insert(RETRY_AFTER, HeaderValue::from_static("1"));
            response
        }
        _ => unavailable(),
    }
}

impl<P: BatchPublisher, Q: Operations> Http<P, Q> {
    fn status(&self) -> Option<Value> {
        self.state
            .borrow()
            .as_ref()
            .filter(|(at, _)| at.elapsed() < Duration::from_secs(10))
            .map(|(_, value)| value.clone())
    }
    async fn connection(
        self: Arc<Self>,
        stream: impl AsyncRead + AsyncWrite + Unpin,
        read_timeout: Duration,
    ) {
        let handler = service_fn(move |request| {
            let http = self.clone();
            async move { Ok::<_, Infallible>(http.handle(request, read_timeout).await) }
        });
        // Bound each incoming request, including requests on a reused connection.
        // Once accepted, a batch must be able to await its database receipt.
        let _ = http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(read_timeout)
            .serve_connection(TokioIo::new(stream), handler)
            .await;
    }

    async fn handle(self: Arc<Self>, request: Request<Incoming>, read_timeout: Duration) -> Reply {
        let uri = request.uri();
        let operation = uri
            .path()
            .strip_prefix(OPERATIONS)
            .filter(|id| is_operation_id(id));
        let polled = match (request.method(), uri.path(), operation) {
            (&Method::GET, "/livez", _) => return reply(200, json!({"status":"live"})),
            (&Method::GET, "/readyz", _) => {
                return if self.status().is_some() {
                    reply(200, json!({"status":"ready"}))
                } else {
                    unavailable()
                }
            }
            (&Method::GET, "/status", _) => {
                return self
                    .status()
                    .map_or_else(unavailable, |state| reply(200, state))
            }
            (&Method::POST, "/api/v1/batches/publish", _) if uri.query().is_none() => None,
            (&Method::GET, _, Some(id)) => match wait(uri.query()) {
                Some(wait) => Some((id.to_owned(), wait)),
                None => return reply(400, json!({"status":"invalid_query"})),
            },
            _ => return reply(404, json!({"status":"not_found"})),
        };
        let mut headers = request.headers().get_all(AUTHORIZATION).iter();
        let credential = headers
            .next()
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .filter(|_| headers.next().is_none());
        let Some(token) = credential else {
            return reply(401, json!({"status":"unauthorized"}));
        };
        let hash = Sha256::digest(token.as_bytes());
        let Some((_, sources)) = self
            .tokens
            .iter()
            .find(|(digest, _)| openssl::memcmp::eq(digest, &hash))
        else {
            return reply(403, json!({"status":"forbidden"}));
        };
        // A poll only reads the queue, so it does not wait for readiness.
        if let Some((id, wait)) = polled {
            return self.poll(sources, &id, wait, read_timeout).await;
        }
        if self.status().is_none() {
            return unavailable();
        }
        let respond_async = prefers_async(request.headers());
        let body = Limited::new(request.into_body(), 1024 * 1024);
        let Ok(Ok(body)) = tokio::time::timeout(read_timeout, body.collect()).await else {
            return reply(400, json!({"status":"invalid_body"}));
        };
        let sources = sources.clone();
        if respond_async {
            // The queue answers once the operation is durably confirmed or
            // already decided, so losing the client must not cancel this step.
            // Publication and its scheduler signal belong to the queue worker.
            let body = body.to_bytes();
            let created = tokio::spawn(async move {
                self.operations
                    .create(self.publisher.clone(), &sources, &body)
                    .await
            });
            return match created.await {
                Ok((code, body)) => operation_reply(code, body, None),
                Err(_) => unavailable(),
            };
        }
        // Once the body has been accepted, losing the HTTP client must not
        // cancel the database work or suppress its scheduler notification.
        let result = tokio::task::spawn_blocking(move || {
            let body = body.to_bytes();
            if let Some(reply) = self.publisher.preflight(&sources, &body, false) {
                return reply;
            }
            if !matches!(self.operations.unfinished(&sources, &body), Ok(false)) {
                return (503, json!({"status":"unavailable"}));
            }
            let (code, response) = self.publisher.publish(&sources, &body);
            if code == 200 {
                self.operations.published();
            }
            (code, response)
        })
        .await;
        match result {
            Ok((503, body)) if body["status"] == "unavailable" => {
                let mut response = reply(503, body);
                response
                    .headers_mut()
                    .insert(RETRY_AFTER, HeaderValue::from_static("5"));
                response
            }
            Ok((code, body)) => reply(code, body),
            Err(_) => unavailable(),
        }
    }

    /// Long waits share the `WAITERS` permits; without one a poll returns the
    /// current state at once. The queue ends a wait as soon as the outcome is
    /// known, and `grace` bounds a queue that overruns the wait.
    async fn poll(&self, sources: &[String], id: &str, wait: u64, grace: Duration) -> Reply {
        let permit = match wait {
            0 => None,
            _ => self.waiters.try_acquire().ok(),
        };
        let wait = if permit.is_some() { wait } else { 0 };
        let answer = self.operations.get(sources, id, wait);
        let budget = if wait == 0 {
            grace.min(Duration::from_secs(MAX_WAIT))
        } else {
            // Queue::poll includes its first read in the wait budget.
            Duration::from_secs(wait) + Duration::from_millis(50)
        };
        match tokio::time::timeout(budget, answer).await {
            Ok((code, body)) => operation_reply(code, body, Some(id)),
            Err(_) => unavailable(),
        }
    }
}

fn probe(config: &Config, journal: &Journal) -> Result<Value> {
    // The scheduler recovers pending writes. Readiness needs the attested
    // installation and generation, never a recovered materialization.
    journal.read(|tx| {
        let generation = super::pinned_generation(tx)?;
        let path = super::generation(config, &generation)?;
        super::Runner::new(config, Some(&path))?;
        let active = crate::release::active(tx)?.map(|opened| opened.build);
        if active.is_none() {
            super::check_generation(tx, &generation)?;
        }
        let build = active
            .clone()
            .or(Journal::pinned(tx)?)
            .ok_or("server: no pinned build")?;
        Ok(json!({
            "status":"ready",
            "release_open":active.is_some(),
            "build_id":build.build_id
        }))
    })
}

/// The writer control of one profile. Snowflake reaches its shared journal
/// through a runtime of its own, so each of its steps runs on a blocking thread.
#[derive(Clone)]
enum Control {
    Sqlite(Journal),
    Snowflake(Arc<snowflake::Service>),
}

impl Control {
    async fn start(config: &Config) -> Result<Self> {
        if config.profile == SchemaProfile::Sqlite {
            return start(config).map(Self::Sqlite);
        }
        let config = config.clone();
        let service = tokio::task::spawn_blocking(move || {
            let service = snowflake::Service::new(&config)?;
            service.start().map(|()| service)
        })
        .await
        .map_err(|_| "server: Snowflake control failed".to_string())??;
        Ok(Self::Snowflake(Arc::new(service)))
    }

    fn spawn(&self, config: &Config) {
        match self {
            Self::Sqlite(_) => {
                tokio::spawn(super::scheduler::run(
                    config.clone(),
                    crate::release::Active,
                ));
                if config.deployments() && !super::deploy::managed() {
                    tokio::spawn(super::deploy::run(config.clone()));
                }
            }
            Self::Snowflake(service) => {
                tokio::spawn(snowflake::run(service.clone()));
            }
        }
    }

    async fn probe(&self, config: &Config) -> Result<Value> {
        let (control, config) = (self.clone(), config.clone());
        tokio::task::spawn_blocking(move || match control {
            Self::Sqlite(journal) => probe(&config, &journal),
            Self::Snowflake(service) => service.probe(),
        })
        .await
        .map_err(|_| "server: probe failed".to_string())?
    }
}

pub async fn serve(config: Config, publisher: impl BatchPublisher) -> Result<()> {
    let tokens = credentials(&config)?;
    super::deploy::github::check(&config).await?;
    let control = Control::start(&config).await?;
    let listener = TcpListener::bind(config.listen)
        .await
        .map_err(|e| format!("server: cannot bind listener: {e}"))?;
    if super::deploy::managed() {
        // Require the same generation and local executors as readiness
        // before releasing the durable publication pause.
        control.probe(&config).await?;
        let settings = config.clone();
        tokio::task::spawn_blocking(move || super::deploy::activate(&settings))
            .await
            .map_err(|_| "deploy: activation failed".to_string())??;
    }
    eprintln!(
        "typeql-server listening on {}",
        listener.local_addr().map_err(|e| e.to_string())?
    );
    control.spawn(&config);
    if config.github.is_some() && !super::deploy::managed() {
        tokio::spawn(super::deploy::github::discover(config.clone()));
    }
    let guard = super::deploy::github::guard(config.clone());
    tokio::pin!(guard);
    // The queue starts and resumes its operations in the background. Its first
    // stage neither delays nor decides HTTP readiness.
    let publisher = Arc::new(publisher);
    let operations = Queue::new(config.clone());
    let (queue, worker) = (operations.clone(), publisher.clone());
    tokio::spawn(async move { queue.run(worker).await });
    let (state_tx, state) = watch::channel(None);
    let service = Arc::new(Http {
        tokens,
        publisher,
        operations,
        waiters: Semaphore::new(WAITERS),
        state,
    });
    // Probes from untrusted clients only read a health snapshot. In
    // particular, they never trigger recovery, model execution or a DB job.
    tokio::spawn(async move {
        loop {
            let value = match control.probe(&config).await {
                Ok(value) => Some((Instant::now(), value)),
                Err(message) => {
                    eprintln!("typeql-server: {message}");
                    None
                }
            };
            if state_tx.send(value).is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
    let slots = Arc::new(Semaphore::new(CONNECTIONS));
    let mut connections = tokio::task::JoinSet::new();
    let shutdown = shutdown();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            result = &mut guard => return result,
            Some(_) = connections.join_next() => {},
            accepted = listener.accept() => {
                let (stream, _) = accepted.map_err(|e| format!("server: cannot accept connection: {e}"))?;
                let Ok(slot) = slots.clone().try_acquire_owned() else {continue};
                let http = service.clone();
                connections.spawn(async move {
                    let _slot = slot;
                    http.connection(stream, Duration::from_secs(60)).await;
                });
            }
        }
    }
    Ok(())
}

async fn shutdown() {
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! {
            _ = term.recv() => (),
            _ = tokio::signal::ctrl_c() => (),
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::pin::Pin;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const READ: Duration = Duration::from_millis(100);
    #[test]
    fn unresolved_attempt_returns_retry_after() {
        let response = reply(
            503,
            json!({"status":"previous_attempt_unresolved","retry_after_seconds":31}),
        );
        assert_eq!(response.headers()[RETRY_AFTER], "31");
    }

    const POST: &str = "POST /api/v1/batches/publish HTTP/1.1\r\nHost: local\r\nAuthorization: Bearer token\r\nConnection: close\r\nContent-Length: 2\r\n\r\n";
    const ASYNC: &str = "POST /api/v1/batches/publish HTTP/1.1\r\nHost: local\r\nAuthorization: Bearer token\r\nPrefer: respond-async\r\nConnection: close\r\nContent-Length: 2\r\n\r\n{}";
    const ID: &str = "0123456789abcdef0123456789abcdef";
    const OPERATION: &str = "/api/v1/operations/0123456789abcdef0123456789abcdef";

    struct Slow(Option<tokio::sync::mpsc::UnboundedSender<&'static str>>);
    impl BatchPublisher for Slow {
        fn publish(&self, _: &[String], body: &[u8]) -> (u16, Value) {
            assert_eq!(body, b"{}");
            if let Some(tx) = &self.0 {
                tx.send("started").unwrap();
            }
            std::thread::sleep(READ * 2);
            if let Some(tx) = &self.0 {
                tx.send("committed").unwrap();
            }
            (200, json!({"status":"published"}))
        }
    }

    /// One call into the queue: the token sources and the body or the poll.
    #[derive(Debug, PartialEq)]
    enum Call {
        Create(Vec<String>, Vec<u8>),
        Get(Vec<String>, String, u64),
    }

    type Answer = Pin<Box<dyn Future<Output = (u16, Value)> + Send>>;

    /// A synthetic queue: it records every call and answers by its script.
    struct Fake {
        log: Mutex<Vec<Call>>,
        script: Box<dyn Fn(&Call) -> Answer + Send + Sync>,
    }

    impl Fake {
        fn new(script: impl Fn(&Call) -> Answer + Send + Sync + 'static) -> Self {
            Self {
                log: Mutex::default(),
                script: Box::new(script),
            }
        }

        fn answer(&self, call: Call) -> Answer {
            let answer = (self.script)(&call);
            self.log.lock().unwrap().push(call);
            answer
        }

        /// The calls since the previous check.
        fn calls(&self) -> Vec<Call> {
            std::mem::take(&mut *self.log.lock().unwrap())
        }
    }

    impl Operations for Fake {
        fn create<P: BatchPublisher>(
            &self,
            _publisher: Arc<P>,
            sources: &[String],
            body: &[u8],
        ) -> impl Future<Output = (u16, Value)> + Send {
            self.answer(Call::Create(sources.to_vec(), body.to_vec()))
        }

        fn get(
            &self,
            sources: &[String],
            id: &str,
            wait: u64,
        ) -> impl Future<Output = (u16, Value)> + Send {
            self.answer(Call::Get(sources.to_vec(), id.to_owned(), wait))
        }
    }

    fn now(code: u16, body: Value) -> Answer {
        Box::pin(std::future::ready((code, body)))
    }

    fn later(answer: impl Future<Output = (u16, Value)> + Send + 'static) -> Answer {
        Box::pin(answer)
    }

    fn pending(status: &str) -> Value {
        json!({"status": status, "operation_id": ID})
    }

    fn sources() -> Vec<String> {
        vec!["raw.USERS".into()]
    }

    /// The queue of a request that must stay synchronous.
    fn unused() -> Fake {
        Fake::new(|call| panic!("unexpected queue call {call:?}"))
    }

    /// A queue whose operations stay pending.
    fn pending_queue() -> Fake {
        Fake::new(|call| match call {
            Call::Create(..) => now(202, pending("queued")),
            Call::Get(..) => now(202, pending("checking")),
        })
    }

    fn service(publisher: Slow, operations: Fake) -> Arc<Http<Slow, Fake>> {
        serving(publisher, operations, Some((Instant::now(), json!({}))))
    }

    fn serving(
        publisher: Slow,
        operations: Fake,
        health: Option<(Instant, Value)>,
    ) -> Arc<Http<Slow, Fake>> {
        let (_, state) = watch::channel(health);
        Arc::new(Http {
            tokens: vec![(Sha256::digest(b"token").into(), sources())],
            publisher: Arc::new(publisher),
            operations,
            waiters: Semaphore::new(WAITERS),
            state,
        })
    }

    async fn send(http: &Arc<Http<Slow, Fake>>, request: &str) -> String {
        let (mut client, stream) = tokio::io::duplex(8192);
        client.write_all(request.as_bytes()).await.unwrap();
        let server = tokio::spawn(http.clone().connection(stream, READ));
        let mut response = String::new();
        tokio::time::timeout(Duration::from_secs(5), client.read_to_string(&mut response))
            .await
            .unwrap()
            .unwrap();
        server.await.unwrap();
        response
    }

    async fn exchange(request: &str) -> String {
        send(&service(Slow(None), unused()), request).await
    }

    fn get_request(target: &str, token: &str) -> String {
        format!("GET {target} HTTP/1.1\r\nHost: local\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n")
    }

    /// The values of one header of a raw response, the name in any case.
    fn header<'a>(response: &'a str, name: &str) -> Vec<&'a str> {
        let (head, _) = response.split_once("\r\n\r\n").unwrap();
        head.lines()
            .filter_map(|line| line.split_once(": "))
            .filter(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
            .collect()
    }

    fn body(response: &str) -> Value {
        serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
    }

    #[tokio::test]
    async fn client_disconnect_does_not_cancel_accepted_work() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let http = service(Slow(Some(tx)), unused());
        let (mut client, stream) = tokio::io::duplex(8192);
        client
            .write_all(format!("{POST}{{}}").as_bytes())
            .await
            .unwrap();
        let server = tokio::spawn(http.connection(stream, READ));
        assert_eq!(rx.recv().await, Some("started"));
        drop(client);
        server.abort();
        assert_eq!(rx.recv().await, Some("committed"));
    }

    #[tokio::test]
    async fn reads_expire_but_publication_waits_for_the_database() {
        let response = exchange(&format!("{POST}{{}}")).await;
        assert!(response.starts_with("HTTP/1.1 200") && response.contains("published"));
        assert!(exchange(POST).await.starts_with("HTTP/1.1 400"));
        assert!(!exchange("POST /api/v1").await.contains("published"));
    }

    #[tokio::test]
    async fn operations_have_one_path_and_one_parameter() {
        let http = service(Slow(None), pending_queue());
        for (query, wait) in [("", 0), ("?wait=0", 0), ("?wait=7", 7), ("?wait=20", 20)] {
            let response = send(&http, &get_request(&format!("{OPERATION}{query}"), "token")).await;
            assert!(response.starts_with("HTTP/1.1 202"), "{query}: {response}");
            assert_eq!(
                http.operations.calls(),
                [Call::Get(sources(), ID.into(), wait)]
            );
        }
        for query in [
            "?",
            "?wait",
            "?wait=",
            "?wait=21",
            "?wait=05",
            "?wait=+5",
            "?wait=-1",
            "?wait=1.5",
            "?wait=%31",
            "?WAIT=1",
            "?wait=1&wait=1",
            "?wait=1&x=1",
            "?x=1",
        ] {
            let response = send(&http, &get_request(&format!("{OPERATION}{query}"), "token")).await;
            assert!(response.starts_with("HTTP/1.1 400"), "{query}: {response}");
        }
        for target in [
            format!("/api/v1/operations/{}", ID.to_ascii_uppercase()),
            format!("/api/v1/operations/{}", &ID[1..]),
            format!("/api/v1/operations/{ID}0"),
            format!("/api/v1/operations/{}g", &ID[1..]),
            format!("/api/v1/operations/{ID}/"),
            format!("/api/v1//operations/{ID}"),
            "/api/v1/operations/".into(),
            "/api/v1/operations".into(),
        ] {
            let response = send(&http, &get_request(&target, "token")).await;
            assert!(response.starts_with("HTTP/1.1 404"), "{target}: {response}");
        }
        let post = format!("POST {OPERATION} HTTP/1.1\r\nHost: local\r\nAuthorization: Bearer token\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
        assert!(send(&http, &post).await.starts_with("HTTP/1.1 404"));
        // The publication keeps its v1 route: a query is still not found.
        let query = ASYNC.replacen("publish HTTP", "publish?wait=1 HTTP", 1);
        assert!(send(&http, &query).await.starts_with("HTTP/1.1 404"));
        assert!(http.operations.calls().is_empty());
    }

    #[tokio::test]
    async fn pending_operations_carry_canonical_headers() {
        let http = service(Slow(None), pending_queue());
        let polled = get_request(&format!("{OPERATION}?wait=20"), "token");
        for (request, status) in [(ASYNC, "queued"), (polled.as_str(), "checking")] {
            let response = send(&http, request).await;
            assert!(response.starts_with("HTTP/1.1 202"), "{response}");
            assert_eq!(header(&response, "location"), [OPERATION]);
            assert_eq!(header(&response, "retry-after"), ["1"]);
            assert_eq!(body(&response), pending(status));
        }
        // Preferences form a case-insensitive list over one or more fields.
        let listed = ASYNC.replace(
            "respond-async",
            "handling=lenient\r\nPrefer: wait=5, Respond-Async ; x=1",
        );
        assert!(send(&http, &listed).await.starts_with("HTTP/1.1 202"));
        assert_eq!(http.operations.calls().len(), 3);
        // Without the preference the synchronous v1 publication answers.
        let other = ASYNC.replace("respond-async", "respond-asynchronously");
        for request in [format!("{POST}{{}}"), other] {
            let response = send(&http, &request).await;
            assert!(response.starts_with("HTTP/1.1 200"), "{response}");
            assert_eq!(body(&response), json!({"status":"published"}));
            assert!(header(&response, "location").is_empty());
        }
        assert!(http.operations.calls().is_empty());
    }

    #[tokio::test]
    async fn malformed_pending_answers_never_reach_headers() {
        for (code, answer) in [
            (
                202,
                json!({"status":"queued","operation_id":"0\r\nset-cookie: a=b"}),
            ),
            (
                202,
                json!({"status":"queued","operation_id":ID.to_ascii_uppercase()}),
            ),
            (
                202,
                json!({"status":"queued","operation_id":format!("{ID}?wait=1")}),
            ),
            (202, json!({"status":"queued","operation_id":7})),
            (202, json!({"status":"queued"})),
            (202, json!({"operation_id":ID})),
            (202, json!({"status":"published","operation_id":ID})),
            (202, json!([ID])),
            (201, pending("queued")),
            (204, pending("queued")),
            (303, pending("queued")),
        ] {
            let shown = answer.to_string();
            let http = service(Slow(None), Fake::new(move |_| now(code, answer.clone())));
            for request in [ASYNC.to_string(), get_request(OPERATION, "token")] {
                let response = send(&http, &request).await;
                assert!(
                    response.starts_with("HTTP/1.1 503"),
                    "{code} {shown}: {response}"
                );
                assert!(header(&response, "location").is_empty());
                assert!(header(&response, "retry-after").is_empty());
                assert!(!response.contains("set-cookie"));
            }
        }
        // A poll accepts only the identifier it asked for.
        let other = "f".repeat(32);
        let http = service(
            Slow(None),
            Fake::new(move |_| now(202, json!({"status":"checking","operation_id":other}))),
        );
        let response = send(&http, &get_request(OPERATION, "token")).await;
        assert!(response.starts_with("HTTP/1.1 503") && header(&response, "location").is_empty());
    }

    #[tokio::test]
    async fn operations_pass_the_v1_checks_with_the_token_sources() {
        let http = service(Slow(None), pending_queue());
        let anonymous = ASYNC.replace("Authorization: Bearer token\r\n", "");
        assert!(send(&http, &anonymous).await.starts_with("HTTP/1.1 401"));
        let stranger = ASYNC.replace("Bearer token", "Bearer other");
        assert!(send(&http, &stranger).await.starts_with("HTTP/1.1 403"));
        let truncated = ASYNC.trim_end_matches("{}");
        assert!(send(&http, truncated).await.starts_with("HTTP/1.1 400"));
        let anonymous =
            format!("GET {OPERATION} HTTP/1.1\r\nHost: local\r\nConnection: close\r\n\r\n");
        assert!(send(&http, &anonymous).await.starts_with("HTTP/1.1 401"));
        let stranger = get_request(OPERATION, "other");
        assert!(send(&http, &stranger).await.starts_with("HTTP/1.1 403"));
        assert!(http.operations.calls().is_empty());
        assert!(send(&http, ASYNC).await.starts_with("HTTP/1.1 202"));
        assert!(send(&http, &get_request(OPERATION, "token"))
            .await
            .starts_with("HTTP/1.1 202"));
        assert_eq!(
            http.operations.calls(),
            [
                Call::Create(sources(), b"{}".to_vec()),
                Call::Get(sources(), ID.into(), 0)
            ]
        );
        // A stale health snapshot stops new operations but not polls.
        let unready = serving(Slow(None), pending_queue(), None);
        assert!(send(&unready, ASYNC).await.starts_with("HTTP/1.1 503"));
        let response = send(&unready, &get_request(OPERATION, "token")).await;
        assert!(response.starts_with("HTTP/1.1 202"), "{response}");
        assert_eq!(
            unready.operations.calls(),
            [Call::Get(sources(), ID.into(), 0)]
        );
    }

    #[tokio::test]
    async fn a_wait_ends_as_soon_as_the_outcome_is_known() {
        let rejection = json!({
            "status":"rejected",
            "source":"raw.USERS",
            "generation":"initial",
            "batch_id":42,
            "violations":[
                {"version":1,"id":[18291],"revision":7,"column":"EMAIL","error":"Unexpected NULL"}
            ]
        });
        let decided = Arc::new(tokio::sync::Notify::new());
        let (outcome, answer) = (decided.clone(), rejection.clone());
        let http = service(
            Slow(None),
            Fake::new(move |call| {
                let (outcome, answer) = (outcome.clone(), answer.clone());
                let wait = match call {
                    Call::Get(.., wait) => *wait,
                    Call::Create(..) => 0,
                };
                later(async move {
                    tokio::select! {
                        _ = outcome.notified() => (422, answer),
                        _ = tokio::time::sleep(Duration::from_secs(wait)) => (202, pending("checking")),
                    }
                })
            }),
        );
        tokio::spawn(async move {
            tokio::time::sleep(READ / 2).await;
            decided.notify_one();
        });
        let started = Instant::now();
        let response = send(
            &http,
            &get_request(&format!("{OPERATION}?wait=20"), "token"),
        )
        .await;
        assert!(started.elapsed() < Duration::from_secs(2), "{response}");
        assert!(response.starts_with("HTTP/1.1 422"), "{response}");
        assert_eq!(body(&response), rejection);
        assert!(header(&response, "location").is_empty());
        assert_eq!(
            http.operations.calls(),
            [Call::Get(sources(), ID.into(), 20)]
        );

        // The receipt and an early rejection at submission keep their v1 form.
        let receipt = json!({"status":"published","source":"raw.USERS","generation":"initial","batch_id":42,"rows":1533});
        let conflict =
            json!({"status":"conflict","source":"raw.USERS","generation":"initial","batch_id":42});
        let answers = (receipt.clone(), conflict.clone());
        let http = service(
            Slow(None),
            Fake::new(move |call| match call {
                Call::Create(..) => now(409, answers.1.clone()),
                Call::Get(..) => now(200, answers.0.clone()),
            }),
        );
        let response = send(&http, ASYNC).await;
        assert!(response.starts_with("HTTP/1.1 409") && header(&response, "location").is_empty());
        assert_eq!(body(&response), conflict);
        let response = send(&http, &get_request(OPERATION, "token")).await;
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert_eq!(body(&response), receipt);
    }

    #[tokio::test]
    async fn long_waits_leave_room_for_status_checks_and_publication() {
        let gate = Arc::new(Semaphore::new(0));
        let (tx, mut waiting) = tokio::sync::mpsc::unbounded_channel();
        let held = gate.clone();
        let http = service(
            Slow(None),
            Fake::new(move |call| {
                let (held, tx) = (held.clone(), tx.clone());
                let wait = match call {
                    Call::Get(.., wait) => *wait,
                    Call::Create(..) => 0,
                };
                later(async move {
                    if wait > 0 {
                        tx.send(()).unwrap();
                        // A closed gate releases every waiter.
                        let _ = held.acquire().await;
                    }
                    (202, pending("checking"))
                })
            }),
        );
        let long = get_request(&format!("{OPERATION}?wait=20"), "token");
        let mut waiters = Vec::new();
        for _ in 0..WAITERS {
            let (http, long) = (http.clone(), long.clone());
            waiters.push(tokio::spawn(async move { send(&http, &long).await }));
        }
        for _ in 0..WAITERS {
            tokio::time::timeout(Duration::from_secs(5), waiting.recv())
                .await
                .unwrap()
                .unwrap();
        }
        // Every long wait is taken: a further poll returns the state at once.
        let response = send(&http, &long).await;
        assert!(response.starts_with("HTTP/1.1 202"), "{response}");
        assert_eq!(header(&response, "retry-after"), ["1"]);
        assert_eq!(
            http.operations.calls().last(),
            Some(&Call::Get(sources(), ID.into(), 0))
        );
        let ready = "GET /readyz HTTP/1.1\r\nHost: local\r\nConnection: close\r\n\r\n";
        assert!(send(&http, ready).await.starts_with("HTTP/1.1 200"));
        assert!(send(&http, &format!("{POST}{{}}"))
            .await
            .starts_with("HTTP/1.1 200"));
        gate.close();
        for waiter in waiters {
            assert!(waiter.await.unwrap().starts_with("HTTP/1.1 202"));
        }
        assert_eq!(http.waiters.available_permits(), WAITERS);
    }

    #[tokio::test]
    async fn a_stuck_queue_cannot_hold_a_poll() {
        let http = service(
            Slow(None),
            Fake::new(|_| later(std::future::pending::<(u16, Value)>())),
        );
        let response = send(&http, &get_request(OPERATION, "token")).await;
        assert!(response.starts_with("HTTP/1.1 503"), "{response}");
        assert_eq!(http.waiters.available_permits(), WAITERS);
    }

    #[tokio::test]
    async fn a_lost_client_does_not_cancel_a_submission() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let http = service(
            Slow(None),
            Fake::new(move |_| {
                let tx = tx.clone();
                later(async move {
                    tx.send("started").unwrap();
                    tokio::time::sleep(READ * 2).await;
                    tx.send("confirmed").unwrap();
                    (202, pending("queued"))
                })
            }),
        );
        let (mut client, stream) = tokio::io::duplex(8192);
        client.write_all(ASYNC.as_bytes()).await.unwrap();
        let server = tokio::spawn(http.connection(stream, READ));
        assert_eq!(rx.recv().await, Some("started"));
        drop(client);
        server.abort();
        assert_eq!(rx.recv().await, Some("confirmed"));
    }
}
