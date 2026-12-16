use super::{reconcile, start, Config, Journal, Result, WAKE};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    body::Incoming, header::AUTHORIZATION, server::conn::http1, service::service_fn, Method,
    Request, Response, StatusCode,
};
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::{
    net::TcpListener,
    sync::{watch, Semaphore},
};

/// The publisher parses the canonical request exactly once and checks
/// source membership before resolving any physical addresses.
pub trait BatchPublisher: Send + Sync + 'static {
    fn publish(&self, sources: &[String], body: &[u8]) -> (u16, Value);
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

struct Http<P> {
    tokens: Credentials,
    publisher: P,
    state: watch::Receiver<Option<(Instant, Value)>>,
}

type Reply = Response<Full<Bytes>>;

fn reply(code: u16, value: Value) -> Reply {
    Response::builder()
        .status(StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
        .header("Content-Type", "application/json")
        .header("Cache-Control", "no-store")
        .body(Full::new(Bytes::from(value.to_string())))
        .unwrap()
}

fn unavailable() -> Reply {
    reply(503, json!({"status":"unavailable"}))
}

impl<P: BatchPublisher> Http<P> {
    fn status(&self) -> Option<Value> {
        self.state
            .borrow()
            .as_ref()
            .filter(|(at, _)| at.elapsed() < Duration::from_secs(10))
            .map(|(_, value)| value.clone())
    }
    async fn handle(self: Arc<Self>, request: Request<Incoming>) -> Reply {
        match (request.method(), request.uri().path()) {
            (&Method::GET, "/livez") => return reply(200, json!({"status":"live"})),
            (&Method::GET, "/readyz") => {
                return if self.status().is_some() {
                    reply(200, json!({"status":"ready"}))
                } else {
                    unavailable()
                }
            }
            (&Method::GET, "/status") => {
                return self
                    .status()
                    .map_or_else(unavailable, |state| reply(200, state))
            }
            (&Method::POST, "/api/v1/batches/publish") if request.uri().query().is_none() => (),
            _ => return reply(404, json!({"status":"not_found"})),
        }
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
        if self.status().is_none() {
            return unavailable();
        }
        let Ok(body) = Limited::new(request.into_body(), 1024 * 1024)
            .collect()
            .await
        else {
            return reply(400, json!({"status":"invalid_body"}));
        };
        let sources = sources.clone();
        let result =
            tokio::task::spawn_blocking(move || self.publisher.publish(&sources, &body.to_bytes()))
                .await;
        match result {
            Ok((code, body)) => {
                if code == 200 {
                    WAKE.notify_one();
                }
                reply(code, body)
            }
            Err(_) => unavailable(),
        }
    }
}

fn probe(config: &Config, journal: &Journal) -> Result<Value> {
    reconcile(config, journal)?;
    journal.transaction(|tx| {
        let active = crate::release::active(tx)?.map(|opened| opened.build);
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

pub async fn serve(config: Config, publisher: impl BatchPublisher) -> Result<()> {
    let tokens = credentials(&config)?;
    let journal = start(&config)?;
    let listener = TcpListener::bind(config.listen)
        .await
        .map_err(|e| format!("server: cannot bind listener: {e}"))?;
    eprintln!(
        "typeql-server listening on {}",
        listener.local_addr().map_err(|e| e.to_string())?
    );
    tokio::spawn(super::scheduler::run(
        config.clone(),
        crate::release::Active,
    ));
    if config.pull_requests.is_some() {
        tokio::spawn(super::deploy::run(config.clone()));
    }
    let (state_tx, state) = watch::channel(None);
    let service = Arc::new(Http {
        tokens,
        publisher,
        state,
    });
    // Probes from untrusted clients only read a health snapshot. In
    // particular, they never trigger recovery, model execution or a DB job.
    tokio::spawn(async move {
        loop {
            let config = config.clone();
            let journal = journal.clone();
            let status = tokio::task::spawn_blocking(move || probe(&config, &journal)).await;
            let value = match status {
                Ok(Ok(value)) => Some((Instant::now(), value)),
                Ok(Err(message)) => {
                    eprintln!("typeql-server: {message}");
                    None
                }
                Err(_) => None,
            };
            if state_tx.send(value).is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
    let slots = Arc::new(Semaphore::new(64));
    let mut connections = tokio::task::JoinSet::new();
    let shutdown = shutdown();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            Some(_) = connections.join_next() => {},
            accepted = listener.accept() => {
                let (stream, _) = accepted.map_err(|e| format!("server: cannot accept connection: {e}"))?;
                let Ok(slot) = slots.clone().try_acquire_owned() else {continue};
                let http = service.clone();
                connections.spawn(async move {
                    let _slot = slot;
                    let handler = service_fn(move |request| {
                        let http = http.clone();
                        async move { Ok::<_, Infallible>(http.handle(request).await) }
                    });
                    let _ = tokio::time::timeout(Duration::from_secs(60),
                        http1::Builder::new().serve_connection(TokioIo::new(stream),handler)).await;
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
