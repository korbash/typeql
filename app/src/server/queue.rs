//! Durable queue for the optional asynchronous batch publication (HTTP v1).
//! Every attempt is one record: pending, published or failed. Each change is
//! a compare-and-set on the store's shared revision; no transaction is held
//! while waiting or publishing. Only the standard BatchPublisher decides a
//! publication: the queue orders attempts and keeps their original replies.
//!
//! Within one source and generation a batch waits for every pending smaller
//! batch. A refused batch makes its queued successors wait for a published
//! attempt of the same key; a gap without a queued predecessor is left to
//! the publisher. 503 and indeterminate outcomes are retried under the same
//! key with backoff. Filesystem notifications or a slow reconciliation
//! scan also recover interrupted submissions on otherwise idle replicas.
use super::{BatchPublisher, Config, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::{watch, Notify};
use tokio::time::{timeout_at, Instant};
use typeql_protocol::refresh::{
    publish::{PublishReply, PublishRequest},
    SchemaProfile,
};

mod sqlite;
pub(super) use sqlite::initialize;
#[cfg(test)]
mod tests;
mod worker;

/// Compare-and-set attempts per change before reporting the store busy.
const ATTEMPTS: usize = 16;
/// Sources published concurrently. Batches of one source never overlap.
const PARALLEL: usize = 4;
/// Recovery scan, including idle replicas without a filesystem watcher.
const RESCAN: Duration = Duration::from_secs(60);
const MAX_WAIT: u64 = 20;

/// (id, key, state, body) as in `connectors::snowflake::queue`.
type Row = (String, String, String, String);

/// Retain a checked transport for at most one synchronous transition. No
/// transaction or transport crosses an await or a call to the publisher.
type Commit<'a> = Box<dyn FnOnce(&str, &str, &str, &str) -> Result<bool> + 'a>;

struct Snapshot<'a> {
    rev: u64,
    refused: bool,
    commit: Commit<'a>,
}

/// The records of the current server only. Every write is conditional on
/// the observed revision and returns false when another writer advanced it.
trait Store: Send + Sync + 'static {
    fn load(&self, filter: &str, value: &str) -> Result<(u64, Vec<Row>)>;
    fn put(&self, rev: u64, id: &str, key: &str, state: &str, body: &str) -> Result<bool>;

    fn lookup(&self, id: &str) -> Result<Vec<Row>> {
        Ok(self.load("id", id)?.1)
    }

    fn at(&self, rev: u64) -> Snapshot<'_> {
        Snapshot {
            rev,
            refused: false,
            commit: Box::new(move |id, key, state, body| self.put(rev, id, key, state, body)),
        }
    }

    fn observe(
        &self,
        filter: &str,
        value: &str,
        previous: Option<&str>,
    ) -> Result<(Snapshot<'_>, Vec<Row>)> {
        let (rev, rows) = self.load(filter, value)?;
        let mut snapshot = self.at(rev);
        if rows.is_empty() {
            if let Some(key) = previous {
                // A competing change between the reads invalidates this CAS.
                snapshot.refused = !self.load("refused", key)?.1.is_empty();
            }
        }
        Ok((snapshot, rows))
    }
}

struct Snowflake(Config);

impl Store for Snowflake {
    fn lookup(&self, id: &str) -> Result<Vec<Row>> {
        crate::connectors::snowflake::queue::lookup(&self.0.scope, &self.0.project, id)
    }

    fn observe(
        &self,
        filter: &str,
        value: &str,
        previous: Option<&str>,
    ) -> Result<(Snapshot<'_>, Vec<Row>)> {
        let (view, rows) = crate::connectors::snowflake::queue::observe(
            &self.0.scope,
            &self.0.project,
            filter,
            value,
            previous,
        )?;
        let snapshot = Snapshot {
            rev: view.rev,
            refused: view.refused,
            commit: Box::new(move |id, key, state, body| view.put(id, key, state, body)),
        };
        Ok((snapshot, rows))
    }

    fn load(&self, filter: &str, value: &str) -> Result<(u64, Vec<Row>)> {
        let (snapshot, rows) = self.observe(filter, value, None)?;
        Ok((snapshot.rev, rows))
    }

    fn put(&self, rev: u64, id: &str, key: &str, state: &str, body: &str) -> Result<bool> {
        crate::connectors::snowflake::queue::update(
            &self.0.scope,
            &self.0.project,
            rev,
            id,
            key,
            state,
            body,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Queued,
    Checking,
    Published,
    Failed,
}

impl Status {
    fn state(self) -> &'static str {
        match self {
            Self::Queued | Self::Checking => "pending",
            Self::Published => "published",
            Self::Failed => "failed",
        }
    }
}

/// Renewing a live attempt keeps its token stable. A transfer or retry
/// always changes that token, including retries on this same controller.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Claim {
    owner: String,
    until: u64,
    token: String,
}

/// The opaque record body. No credentials or caller sources are stored.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Operation {
    version: u32,
    project: String,
    request: PublishRequest,
    status: Status,
    /// Store revision at submission: the order of chains of one source.
    order: u64,
    /// Keys of refused predecessors that need a published attempt first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    after: Vec<u64>,
    /// Snowflake only. A second controller defers replay while the first
    /// should still be alive. Publication also checks the active claim token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    claim: Option<Claim>,
    /// The publisher's original reply of a final attempt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reply: Option<(u16, Value)>,
}

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    id: String,
    key: String,
    op: Operation,
}

/// A read after a lost acknowledgement may observe a later transition.
enum Written {
    Confirmed,
    Stale,
    Advanced(Entry),
}

enum Submitted {
    Stored(Entry),
    Differs,
    Published,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Depends only on the identity of the batch, never on its contents.
fn fingerprint(request: &PublishRequest) -> String {
    key_at(request, request.batch_id)
}

fn key_at(request: &PublishRequest, batch: u64) -> String {
    let identity = json!([request.source, request.generation, batch]);
    format!("{:x}", Sha256::digest(identity.to_string()))
}

fn follows(entry: &Entry, before: &Entry) -> bool {
    let (a, b) = (&entry.op.request, &before.op.request);
    a.source == b.source && a.generation == b.generation && a.batch_id > b.batch_id
}

fn backoff(attempt: u32) -> Duration {
    Duration::from_millis(250 << attempt.min(8)).min(Duration::from_secs(60))
}

fn unavailable() -> (u16, Value) {
    (503, json!(PublishReply::Unavailable))
}

fn not_found() -> (u16, Value) {
    (404, json!({"status": "not_found"}))
}

fn answer(entry: &Entry) -> (u16, Value) {
    entry.op.reply.clone().unwrap_or_else(|| {
        (
            202,
            json!({"status": entry.op.status, "operation_id": entry.id}),
        )
    })
}

/// The standard publisher off the runtime. `None` is an indeterminate
/// outcome: the caller retries under the same key.
async fn call<P: BatchPublisher>(
    publisher: Arc<P>,
    sources: Vec<String>,
    request: &PublishRequest,
) -> Option<(u16, Value)> {
    let body = serde_json::to_vec(request).ok()?;
    let reply = tokio::task::spawn_blocking(move || publisher.publish(&sources, &body))
        .await
        .ok()?;

    Some(reply)
}

struct Shared {
    config: Config,
    store: Box<dyn Store>,
    /// Wakes the worker: new work, a poll of pending work or a completion.
    signal: Arc<Notify>,
    instance: String,
    lease: Duration,
    /// Long polls by operation id, including commits by other instances.
    waiters: Mutex<HashMap<String, watch::Sender<Option<Entry>>>>,
    /// Coalesce hints from concurrent GETs for the same unfinished work.
    known: Mutex<HashSet<String>>,
}

impl Shared {
    fn enabled(&self) -> bool {
        self.config.profile == SchemaProfile::Sqlite || self.config.snowflake_queue
    }

    fn decode(&self, (id, key, state, body): Row) -> Result<Entry> {
        let op: Operation = serde_json::from_str(&body).map_err(|e| {
            format!(
                "queue: invalid history v{} operation: {e}",
                typeql_protocol::refresh::HISTORY_VERSION
            )
        })?;
        if op.version != typeql_protocol::refresh::HISTORY_VERSION {
            return Err(format!(
                "queue: unsupported history publication version {}",
                op.version
            ));
        }
        let consistent = match (op.status, &op.reply) {
            (Status::Queued | Status::Checking, None) => true,
            (Status::Published, Some((200, _))) => true,
            (Status::Failed, Some((code, _))) => (400..500).contains(code),
            _ => false,
        };
        let claim = match (self.config.profile, op.status, &op.claim) {
            (SchemaProfile::Snowflake, Status::Checking, Some(attempt)) => {
                hex(&attempt.owner, 32) && hex(&attempt.token, 32)
            }
            (SchemaProfile::Snowflake, Status::Checking, None) => false,
            (_, _, claim) => claim.is_none(),
        };
        (consistent
            && claim
            && hex(&id, 32)
            && state == op.status.state()
            && op.project == self.config.project
            && op.request.valid()
            && key == fingerprint(&op.request))
        .then_some(Entry { id, key, op })
        .ok_or_else(|| "queue: invalid stored operation".into())
    }

    fn announce(&self, entry: &Entry) {
        if let Some(waiters) = lock(&self.waiters).get(&entry.id) {
            waiters.send_if_modified(|last| {
                // A slow observer may finish reading an older snapshot after
                // the worker has already sent the terminal result.
                if last.as_ref().is_some_and(|prior| {
                    prior.op.reply.is_some()
                        || prior.op.status == entry.op.status
                        || entry.op.status == Status::Queued
                }) {
                    return false;
                }
                *last = Some(entry.clone());
                true
            });
        }
    }

    fn entries(&self, rows: Vec<Row>) -> Result<Vec<Entry>> {
        rows.into_iter().map(|r| self.decode(r)).collect()
    }

    fn lookup(&self, id: &str) -> Result<Vec<Entry>> {
        self.entries(self.store.lookup(id)?)
    }

    fn load(&self, filter: &str, value: &str) -> Result<(u64, Vec<Entry>)> {
        let (rev, rows) = self.store.load(filter, value)?;
        Ok((rev, self.entries(rows)?))
    }

    fn observe(
        &self,
        filter: &str,
        value: &str,
        previous: Option<&str>,
    ) -> Result<(Snapshot<'_>, Vec<Entry>)> {
        let (snapshot, rows) = self.store.observe(filter, value, previous)?;
        Ok((snapshot, self.entries(rows)?))
    }

    fn write(&self, snapshot: Snapshot<'_>, entry: &Entry) -> Result<bool> {
        Ok(matches!(self.persist(snapshot, entry)?, Written::Confirmed))
    }

    fn persist(&self, snapshot: Snapshot<'_>, entry: &Entry) -> Result<Written> {
        let body = serde_json::to_string(&entry.op).map_err(|_| "queue: cannot encode record")?;
        let state = entry.op.status.state();
        match (snapshot.commit)(&entry.id, &entry.key, state, &body) {
            Ok(false) => return Ok(Written::Stale),
            Ok(true) => self.announce(entry),
            Err(error) => {
                // COMMIT can succeed even if its acknowledgement was lost.
                // Always wake existing long polls from the confirmed row.
                let saved = self
                    .lookup(&entry.id)?
                    .into_iter()
                    .find(|r| r.id == entry.id)
                    .ok_or(error)?;
                self.announce(&saved);
                if saved != *entry {
                    return Ok(Written::Advanced(saved));
                }
            }
        }
        Ok(Written::Confirmed)
    }

    /// Acknowledged only once stored. The ID survives a terminal refusal,
    /// even though a subsequent request may reuse the same batch key.
    fn enqueue(&self, request: &PublishRequest, id: &str) -> Result<Submitted> {
        let key = fingerprint(request);
        let previous = request.batch_id - 1;
        let predecessor = (previous > 0).then(|| key_at(request, previous));
        for _ in 0..ATTEMPTS {
            let (snapshot, found) = self.observe("key", &key, predecessor.as_deref())?;
            if let Some(entry) = found.iter().find(|e| e.op.reply.is_none()) {
                if entry.op.request != *request {
                    return Ok(Submitted::Differs);
                }
                return Ok(Submitted::Stored(entry.clone()));
            }
            if found.iter().any(|e| e.op.status == Status::Published) {
                return Ok(Submitted::Published);
            }
            let after = if snapshot.refused {
                vec![previous]
            } else {
                Vec::new()
            };
            let entry = Entry {
                id: id.into(),
                key: key.clone(),
                op: Operation {
                    version: typeql_protocol::refresh::HISTORY_VERSION,
                    project: self.config.project.clone(),
                    request: request.clone(),
                    status: Status::Queued,
                    order: snapshot.rev,
                    after,
                    claim: None,
                    reply: None,
                },
            };
            match self.persist(snapshot, &entry)? {
                Written::Stale => continue,
                Written::Confirmed => return Ok(Submitted::Stored(entry)),
                // Another worker may have finished the new attempt before
                // the ID lookup. Never insert the same ID again after that.
                Written::Advanced(saved)
                    if saved.key == entry.key
                        && saved.op.order == entry.op.order
                        && saved.op.request == *request =>
                {
                    return Ok(Submitted::Stored(saved))
                }
                Written::Advanced(_) => return Err("queue: conflicting operation ID".into()),
            }
        }
        Err("queue: busy".into())
    }

    /// The worker acts for the batch's own source while a configured loader
    /// may publish it. Otherwise the standard publisher refuses the batch.
    fn allowed(&self, source: &str) -> Vec<String> {
        let sources = self.config.loaders.iter().flat_map(|l| &l.sources);
        sources.filter(|s| *s == source).take(1).cloned().collect()
    }
}

/// Subscribed before the first read, so no change after it is lost.
struct Watch<'a> {
    shared: &'a Shared,
    id: String,
    changes: Option<watch::Receiver<Option<Entry>>>,
}

impl<'a> Watch<'a> {
    fn new(shared: &'a Shared, id: &str) -> Self {
        let changes = lock(&shared.waiters)
            .entry(id.into())
            .or_insert_with(|| watch::channel(None).0)
            .subscribe();
        Self {
            shared,
            id: id.into(),
            changes: Some(changes),
        }
    }
}

impl Drop for Watch<'_> {
    fn drop(&mut self) {
        let mut waiters = lock(&self.shared.waiters);
        drop(self.changes.take());
        if waiters
            .get(&self.id)
            .is_some_and(|w| w.receiver_count() == 0)
        {
            waiters.remove(&self.id);
        }
    }
}

/// Cheap to clone. Clones share the store, the worker signal and waiters.
#[derive(Clone)]
pub struct Queue(Arc<Shared>);

impl Queue {
    /// Opens nothing: the store is reached on first use.
    pub fn new(config: Config) -> Self {
        let store: Box<dyn Store> = match config.profile {
            SchemaProfile::Sqlite => Box::new(sqlite::Local::new(config.clone())),
            SchemaProfile::Snowflake => Box::new(Snowflake(config.clone())),
        };
        Self::with(config, store)
    }

    fn with(config: Config, store: Box<dyn Store>) -> Self {
        Self(Arc::new(Shared {
            config,
            store,
            signal: Arc::new(Notify::new()),
            lease: RESCAN,
            instance: uuid::Uuid::new_v4().simple().to_string(),
            waiters: Mutex::default(),
            known: Mutex::default(),
        }))
    }

    async fn blocking<T: Send + 'static>(
        &self,
        action: impl FnOnce(&Arc<Shared>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let shared = self.0.clone();
        tokio::task::spawn_blocking(move || action(&shared))
            .await
            .map_err(|_| "queue: task failed".to_string())?
    }

    /// 202 with the operation id once the store confirmed the attempt. An
    /// identical repeat of unfinished work returns the same id, different
    /// contents for its key 409. A repeat of a published batch is answered by
    /// `publisher`, which compares it with the stored publication. After a
    /// refusal a repeat, corrected or not, is a new attempt.
    pub async fn submit<P: BatchPublisher>(
        &self,
        publisher: Arc<P>,
        sources: &[String],
        body: &[u8],
    ) -> (u16, Value) {
        let Some(request) = PublishRequest::parse(body) else {
            return (400, json!(PublishReply::Invalid));
        };
        if !sources.contains(&request.source) {
            return (403, json!(PublishReply::Forbidden));
        }
        if !self.0.enabled() {
            return unavailable();
        }
        let id = uuid::Uuid::new_v4().simple().to_string();
        let check = publisher.clone();
        let allowed = sources.to_vec();
        let payload = body.to_vec();
        match tokio::task::spawn_blocking(move || check.preflight(&allowed, &payload, true)).await {
            Ok(Some(reply)) => return reply,
            Ok(None) => (),
            Err(_) => return unavailable(),
        }
        let saved = request.clone();
        match self
            .blocking(move |s| {
                let result = s.enqueue(&saved, &id)?;
                if matches!(&result, Submitted::Stored(entry) if entry.op.reply.is_none()) {
                    // A disconnected submitter must not suppress the wakeup.
                    s.signal.notify_one();
                }
                Ok(result)
            })
            .await
        {
            Ok(Submitted::Stored(entry)) => answer(&entry),
            Ok(Submitted::Differs) => (409, json!(PublishReply::Conflict)),
            Ok(Submitted::Published) => call(publisher, sources.to_vec(), &request)
                .await
                .unwrap_or_else(unavailable),
            Err(_) => unavailable(),
        }
    }

    /// 404 unless the operation belongs to this project and one of
    /// `sources`. A final operation returns its original reply at once; a
    /// pending one waits up to `wait` seconds (at most 20), then 202.
    pub async fn poll(&self, sources: &[String], id: &str, wait: u64) -> (u16, Value) {
        let wait = Duration::from_secs(wait.min(MAX_WAIT));
        self.wait(sources, id, wait).await
    }

    async fn wait(&self, sources: &[String], id: &str, wait: Duration) -> (u16, Value) {
        if !hex(id, 32) {
            return not_found();
        }
        if !self.0.enabled() {
            return unavailable();
        }
        let deadline = Instant::now() + wait;
        let mut watch = Watch::new(&self.0, id);
        let owned = id.to_string();
        let read = self.blocking(move |s| s.lookup(&owned));
        let result = if wait.is_zero() {
            read.await
        } else {
            let Ok(result) = timeout_at(deadline, read).await else {
                return unavailable();
            };
            result
        };
        let found = match result {
            Ok(found) => found,
            Err(_) => return unavailable(),
        };
        let Some(mut entry) = found
            .into_iter()
            .find(|e| e.id == id && sources.contains(&e.op.request.source))
        else {
            return not_found();
        };
        if entry.op.reply.is_none()
            && self.0.config.profile == SchemaProfile::Snowflake
            && (lock(&self.0.known).insert(entry.id.clone())
                || (!wait.is_zero() && entry.op.status == Status::Queued)
                || entry
                    .op
                    .claim
                    .as_ref()
                    .is_some_and(|claim| claim.owner != self.0.instance))
        {
            // A new controller may be idle after another's interrupted POST.
            self.0.signal.notify_one();
        }
        self.0.announce(&entry);
        let changes = watch.changes.as_mut().expect("active subscription");
        while entry.op.reply.is_none() {
            match timeout_at(deadline, changes.changed()).await {
                Ok(Ok(())) => {
                    if let Some(next) = changes.borrow_and_update().clone() {
                        entry = next;
                    }
                }
                _ => break,
            }
        }
        answer(&entry)
    }
}
