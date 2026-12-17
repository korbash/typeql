//! Offline regressions. The synthetic publisher behaves like the standard
//! one: it replays an identical batch, refuses other contents and gaps, and
//! rejects a part announcing 13 rows.
use super::*;
use crate::server::Journal;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use typeql_protocol::refresh::publish::Violation;

struct Fixture {
    dir: PathBuf,
    config: Config,
}

impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("queue-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let config: Config = serde_json::from_value(json!({
            "project": "test", "profile": "sqlite",
            "scope": {"connection": "sqlite", "role": "writer", "policy": "all"},
            "repository": dir.join("main.json"), "journal": dir.join("typeql-server.sqlite"),
            "adapter": dir.join("adapter"), "listen": "127.0.0.1:0",
            "loaders": [{"token_env": "TQ_QUEUE_TEST", "sources": ["raw.A", "raw.B"]}]
        }))
        .unwrap();
        Journal::initialize(&config).unwrap();
        Self { dir, config }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[derive(Default)]
struct Fake {
    published: Mutex<BTreeMap<(String, u64), PublishRequest>>,
    calls: Mutex<Vec<(String, u64)>>,
    /// Sources whose publications wait until released.
    hold: Mutex<HashSet<String>>,
    /// Batches whose reply is lost after a successful publication.
    lose: Mutex<HashSet<(String, u64)>>,
}

impl BatchPublisher for Fake {
    fn confirmed(&self, source: &str, _generation: &str, batch: u64) -> bool {
        lock(&self.published).contains_key(&(source.to_string(), batch))
    }
    fn publish(&self, sources: &[String], body: &[u8]) -> (u16, Value) {
        let Some(r) = PublishRequest::parse(body) else {
            return (400, json!(PublishReply::Invalid));
        };
        if !sources.contains(&r.source) {
            return (403, json!(PublishReply::Forbidden));
        }
        lock(&self.calls).push((r.source.clone(), r.batch_id));
        let until = std::time::Instant::now() + Duration::from_secs(30);
        while lock(&self.hold).contains(&r.source) && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        let rows = r.parts[0].expected_rows;
        let done = (200, receipt(&r.source, r.batch_id, rows));
        let key = (r.source.clone(), r.batch_id);
        let mut published = lock(&self.published);
        if let Some(stored) = published.get(&key) {
            return if *stored == r {
                done
            } else {
                (409, json!(PublishReply::Conflict))
            };
        }
        if rows == 13 {
            let violation = Violation {
                error: "rows".into(),
                ..Default::default()
            };
            return (422, json!(r.rejected(violation)));
        }
        if r.batch_id > 1 && !published.contains_key(&(r.source.clone(), r.batch_id - 1)) {
            return (409, json!(PublishReply::Conflict));
        }
        published.insert(key.clone(), r);
        if lock(&self.lose).remove(&key) {
            return unavailable();
        }
        done
    }
}

/// Commits the first change but loses its acknowledgement.
struct Lossy(sqlite::Local, Arc<AtomicBool>);

impl Store for Lossy {
    fn load(&self, filter: &str, value: &str) -> Result<(u64, Vec<Row>)> {
        self.0.load(filter, value)
    }

    fn put(&self, rev: u64, id: &str, key: &str, state: &str, body: &str) -> Result<bool> {
        let stored = self.0.put(rev, id, key, state, body)?;
        if self.1.swap(false, SeqCst) {
            return Err("acknowledgement lost".into());
        }
        Ok(stored)
    }
}

/// Another worker completes the attempt after the INSERT, before the
/// submitting process can resolve the missing acknowledgement by ID.
struct RefusedBeforeReload(sqlite::Local, Arc<AtomicBool>);

impl Store for RefusedBeforeReload {
    fn load(&self, filter: &str, value: &str) -> Result<(u64, Vec<Row>)> {
        self.0.load(filter, value)
    }

    fn put(&self, rev: u64, id: &str, key: &str, state: &str, body: &str) -> Result<bool> {
        let saved = self.0.put(rev, id, key, state, body)?;
        if saved && self.1.swap(false, SeqCst) {
            let mut op: Operation = serde_json::from_str(body).unwrap();
            op.status = Status::Failed;
            op.reply = Some((409, json!(PublishReply::Conflict)));
            assert!(self.0.put(
                rev + 1,
                id,
                key,
                "failed",
                &serde_json::to_string(&op).unwrap()
            )?);
            return Err("acknowledgement lost".into());
        }
        Ok(saved)
    }
}

#[tokio::test]
async fn lost_insert_ack_preserves_an_immediate_refusal_of_that_attempt() {
    let (fixture, _, fake) = setup();
    let store = RefusedBeforeReload(
        sqlite::Local::new(fixture.config.clone()),
        Arc::new(AtomicBool::new(true)),
    );
    let queue = Queue::with(fixture.config.clone(), Box::new(store));
    let refusal = post(&queue, &fake, "raw.A", 1, 5).await;
    assert_eq!(refusal, (409, json!(PublishReply::Conflict)));
    let key = fingerprint(&PublishRequest::parse(&body("raw.A", 1, 5)).unwrap());
    let refused = queue.0.load("refused", &key).unwrap().1;
    assert_eq!(refused.len(), 1);
    let next = id(&post(&queue, &fake, "raw.A", 1, 6).await);
    assert_ne!(refused[0].id, next);
    assert_eq!(queue.poll(&all(), &refused[0].id, 0).await, refusal);
}

#[tokio::test]
async fn stale_queue_records_cannot_be_replayed() {
    let (_fixture, queue, fake) = setup();
    let id = id(&post(&queue, &fake, "raw.A", 1, 0).await);
    let mut row = queue.0.store.lookup(&id).unwrap().pop().unwrap();
    let mut op: Value = serde_json::from_str(&row.3).unwrap();
    op["version"] = json!(2);
    row.3 = op.to_string();
    assert!(queue
        .0
        .decode(row.clone())
        .err()
        .unwrap()
        .contains("unsupported history publication version"));
    op.as_object_mut().unwrap().remove("version");
    op["request"]["kind"] = json!("delta");
    row.3 = op.to_string();
    assert!(queue
        .0
        .decode(row)
        .err()
        .unwrap()
        .contains("invalid history v4"));
}

fn receipt(source: &str, batch: u64, rows: u64) -> Value {
    json!({"status": "published", "source": source, "batch_id": batch, "rows": rows})
}

fn all() -> Vec<String> {
    vec!["raw.A".into(), "raw.B".into()]
}

fn body(source: &str, batch: u64, rows: u64) -> Vec<u8> {
    let parts = [json!({"version": 0, "schema_version": 1, "expected_rows": rows})];
    let request = json!({
        "source": source, "generation": "initial", "batch_id": batch, "parts": parts
    });
    request.to_string().into_bytes()
}

fn setup() -> (Fixture, Queue, Arc<Fake>) {
    let fixture = Fixture::new();
    let queue = Queue::new(fixture.config.clone());
    (fixture, queue, Arc::new(Fake::default()))
}

async fn post(
    queue: &Queue,
    fake: &Arc<Fake>,
    source: &str,
    batch: u64,
    rows: u64,
) -> (u16, Value) {
    queue
        .submit(fake.clone(), &all(), &body(source, batch, rows))
        .await
}

fn id(reply: &(u16, Value)) -> String {
    assert_eq!(reply.0, 202, "{reply:?}");
    reply.1["operation_id"].as_str().unwrap().to_string()
}

fn queued(id: &str, status: &str) -> (u16, Value) {
    (202, json!({"status": status, "operation_id": id}))
}

fn start(queue: &Queue, fake: &Arc<Fake>) -> tokio::task::JoinHandle<()> {
    let (queue, fake) = (queue.clone(), fake.clone());
    tokio::spawn(async move { queue.run(fake).await })
}

async fn settled(queue: &Queue, id: &str) -> (u16, Value) {
    queue.wait(&all(), id, Duration::from_secs(10)).await
}

async fn until(check: impl Fn() -> bool) {
    let wait = async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .unwrap();
}

fn called(fake: &Fake, source: &str, batch: u64) -> bool {
    lock(&fake.calls).contains(&(source.to_string(), batch))
}

#[test]
fn local_store_is_a_compare_and_set_journal() {
    let fixture = Fixture::new();
    let store = sqlite::Local::new(fixture.config.clone());
    let [a, b, c] = ["a", "b", "c"].map(|s| s.repeat(32));
    let key = "d".repeat(64);
    let row = |id: &str, state: &str, body: &str| -> Row {
        (id.into(), key.clone(), state.into(), body.into())
    };
    assert_eq!(store.load("pending", "").unwrap(), (0, vec![]));
    assert!(store.put(0, &a, &key, "pending", "1").unwrap());
    // A stale revision is a conflict, a second open attempt an error.
    assert!(!store.put(0, &b, &key, "pending", "2").unwrap());
    assert!(store.put(1, &b, &key, "pending", "2").is_err());
    assert!(store.put(1, &a, &key, "failed", "3").unwrap());
    // Final records are immutable; failed ones do not block the key.
    assert!(store.put(2, &a, &key, "pending", "4").is_err());
    assert_eq!(store.load("key", &key).unwrap(), (2, vec![]));
    assert!(store.put(2, &b, &key, "pending", "5").unwrap());
    assert!(store.put(3, &b, &key, "published", "6").unwrap());
    // Nothing is queued for a published key.
    assert!(store.put(4, &c, &key, "pending", "7").is_err());
    let published = vec![row(&b, "published", "6")];
    assert_eq!(store.load("key", &key).unwrap(), (4, published));
    assert_eq!(
        store.load("id", &a).unwrap(),
        (4, vec![row(&a, "failed", "3")])
    );
    assert_eq!(store.load("pending", "").unwrap(), (4, vec![]));
    assert!(store.load("pending", &a).is_err());
    assert!(store.put(4, &"A".repeat(32), &key, "pending", "8").is_err());
}

#[tokio::test]
async fn an_unavailable_store_never_acknowledges() {
    let (fixture, queue, fake) = setup();
    std::fs::remove_file(&fixture.config.journal).unwrap();
    assert_eq!(post(&queue, &fake, "raw.A", 1, 5).await, unavailable());
    assert_eq!(queue.poll(&all(), &"0".repeat(32), 0).await, unavailable());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parallel_posts_share_one_attempt() {
    let (_fixture, queue, fake) = setup();
    let posts: Vec<_> = (0..8)
        .map(|_| {
            let (queue, fake) = (queue.clone(), fake.clone());
            tokio::spawn(async move { post(&queue, &fake, "raw.A", 1, 5).await })
        })
        .collect();
    let mut ids = BTreeSet::new();
    for handle in posts {
        ids.insert(id(&handle.await.unwrap()));
    }
    assert_eq!(ids.len(), 1, "{ids:?}");
    let op = ids.pop_first().unwrap();
    // Other contents for the unfinished batch conflict.
    assert_eq!(post(&queue, &fake, "raw.A", 1, 6).await.0, 409);
    let worker = start(&queue, &fake);
    assert_eq!(settled(&queue, &op).await, (200, receipt("raw.A", 1, 5)));
    assert_eq!(lock(&fake.calls).len(), 1);
    worker.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sources_run_in_parallel_and_batches_in_order() {
    let (_fixture, queue, fake) = setup();
    lock(&fake.hold).insert("raw.A".into());
    // Submitted out of order: batch 1 still goes first.
    let a2 = id(&post(&queue, &fake, "raw.A", 2, 4).await);
    let a1 = id(&post(&queue, &fake, "raw.A", 1, 5).await);
    let b1 = id(&post(&queue, &fake, "raw.B", 1, 6).await);
    let worker = start(&queue, &fake);
    assert_eq!(settled(&queue, &b1).await, (200, receipt("raw.B", 1, 6)));
    until(|| called(&fake, "raw.A", 1)).await;
    let short = Duration::from_millis(50);
    assert_eq!(
        queue.wait(&all(), &a1, short).await,
        queued(&a1, "checking")
    );
    // While batch 1 is checked, batch 2 may only wait in the queue.
    assert_eq!(queue.wait(&all(), &a2, short).await, queued(&a2, "queued"));
    lock(&fake.hold).clear();
    assert_eq!(settled(&queue, &a2).await, (200, receipt("raw.A", 2, 4)));
    assert_eq!(settled(&queue, &a1).await, (200, receipt("raw.A", 1, 5)));
    let calls = lock(&fake.calls).clone();
    let order: Vec<u64> = calls
        .iter()
        .filter(|c| c.0 == "raw.A")
        .map(|c| c.1)
        .collect();
    assert_eq!(order, [1, 2]);
    worker.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lost_responses_recover_under_the_same_key() {
    let (fixture, _, fake) = setup();
    let lossy = Lossy(
        sqlite::Local::new(fixture.config.clone()),
        Arc::new(AtomicBool::new(true)),
    );
    let queue = Queue::with(fixture.config.clone(), Box::new(lossy));
    // The store committed the attempt but its acknowledgement was lost.
    let op = id(&post(&queue, &fake, "raw.A", 1, 5).await);
    // The client lost the 202 and repeats the request.
    assert_eq!(id(&post(&queue, &fake, "raw.A", 1, 5).await), op);
    // The publisher's reply is lost after publishing. A restarted server
    // resumes the stored attempt and retries it under the same key.
    lock(&fake.lose).insert(("raw.A".into(), 1));
    let restarted = Queue::new(fixture.config.clone());
    let worker = start(&restarted, &fake);
    assert_eq!(
        settled(&restarted, &op).await,
        (200, receipt("raw.A", 1, 5))
    );
    assert_eq!(lock(&fake.calls).len(), 2);
    assert_eq!(lock(&fake.published).len(), 1);
    worker.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn successor_waits_for_a_corrected_predecessor() {
    let (_fixture, queue, fake) = setup();
    let refused = id(&post(&queue, &fake, "raw.A", 1, 13).await);
    let next = id(&post(&queue, &fake, "raw.A", 2, 7).await);
    let worker = start(&queue, &fake);
    let refusal = settled(&queue, &refused).await;
    assert_eq!(refusal.0, 422, "{refusal:?}");
    // The successor stays queued and unchanged, also when repeated.
    let wait = Duration::from_millis(300);
    assert_eq!(
        queue.wait(&all(), &next, wait).await,
        queued(&next, "queued")
    );
    assert_eq!(id(&post(&queue, &fake, "raw.A", 2, 7).await), next);
    assert!(!called(&fake, "raw.A", 2));
    // A corrected predecessor is a new attempt under the same key.
    let fixed = id(&post(&queue, &fake, "raw.A", 1, 3).await);
    assert_ne!(fixed, refused);
    assert_eq!(settled(&queue, &fixed).await, (200, receipt("raw.A", 1, 3)));
    assert_eq!(settled(&queue, &next).await, (200, receipt("raw.A", 2, 7)));
    // The first attempt keeps its original refusal.
    assert_eq!(queue.poll(&all(), &refused, 0).await, refusal);
    worker.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn long_poll_times_out_and_wakes_early() {
    let (_fixture, queue, fake) = setup();
    lock(&fake.hold).insert("raw.A".into());
    let op = id(&post(&queue, &fake, "raw.A", 1, 5).await);
    let worker = start(&queue, &fake);
    until(|| called(&fake, "raw.A", 1)).await;
    let started = std::time::Instant::now();
    let wait = Duration::from_millis(200);
    assert_eq!(queue.wait(&all(), &op, wait).await, queued(&op, "checking"));
    assert!(started.elapsed() >= wait);
    let release = fake.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        lock(&release.hold).clear();
    });
    let started = std::time::Instant::now();
    assert_eq!(
        queue.poll(&all(), &op, 20).await,
        (200, receipt("raw.A", 1, 5))
    );
    assert!(started.elapsed() < Duration::from_secs(10));
    worker.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn foreign_sources_and_ids_are_not_found() {
    let (_fixture, queue, fake) = setup();
    let (only_a, only_b) = (vec!["raw.A".to_string()], vec!["raw.B".to_string()]);
    let batch = body("raw.A", 1, 5);
    let op = id(&queue.submit(fake.clone(), &only_a, &batch).await);
    assert_eq!(queue.submit(fake.clone(), &only_b, &batch).await.0, 403);
    assert_eq!(queue.submit(fake.clone(), &only_a, b"{}").await.0, 400);
    assert_eq!(queue.poll(&only_b, &op, 0).await, not_found());
    assert_eq!(queue.poll(&only_a, &"0".repeat(32), 0).await, not_found());
    assert_eq!(queue.poll(&only_a, "../x", 0).await, not_found());
    assert_eq!(queue.poll(&only_a, &op, 0).await, queued(&op, "queued"));
    assert!(lock(&fake.calls).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repeats_after_publication_are_checked_by_the_publisher() {
    let (_fixture, queue, fake) = setup();
    let op = id(&post(&queue, &fake, "raw.A", 1, 5).await);
    let worker = start(&queue, &fake);
    let published = (200, receipt("raw.A", 1, 5));
    assert_eq!(settled(&queue, &op).await, published);
    // Never answered from the queue's copy: the publisher compares it.
    assert_eq!(post(&queue, &fake, "raw.A", 1, 5).await, published);
    assert_eq!(lock(&fake.calls).len(), 2);
    assert_eq!(post(&queue, &fake, "raw.A", 1, 6).await.0, 409);
    assert_eq!(queue.poll(&all(), &op, 0).await, published);
    worker.abort();
}

#[test]
fn the_queue_cannot_be_replaced_or_recreated_on_open() {
    let a = Fixture::new();
    let b = Fixture::new();
    let store = sqlite::Local::new(a.config.clone());
    let file = a.config.journal.with_extension("queue.sqlite");
    let foreign = b.config.journal.with_extension("queue.sqlite");
    let saved = a.dir.join("original");
    assert_eq!(store.load("pending", "").unwrap().0, 0);
    std::fs::rename(&file, &saved).unwrap();
    assert!(sqlite::Local::new(a.config.clone())
        .load("pending", "")
        .is_err());
    assert!(!file.exists());
    std::fs::copy(foreign, &file).unwrap();
    assert!(store.load("pending", "").is_err());
    assert!(sqlite::Local::new(a.config.clone())
        .load("pending", "")
        .is_err());
    std::fs::rename(saved, &file).unwrap();
    assert_eq!(store.load("pending", "").unwrap().0, 0);
    std::fs::copy(&b.config.journal, &a.config.journal).unwrap();
    assert!(store.load("pending", "").is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn another_process_can_wait_but_cannot_steal_a_live_publication() {
    let (fixture, first, fake) = setup();
    lock(&fake.hold).insert("raw.A".into());
    let id = id(&post(&first, &fake, "raw.A", 1, 5).await);
    let worker = start(&first, &fake);
    until(|| called(&fake, "raw.A", 1)).await;
    let other = Queue::new(fixture.config.clone());
    let peer = start(&other, &fake);
    let watch = other.clone();
    let poll = tokio::spawn(async move { settled(&watch, &id).await });
    until(|| !lock(&other.0.waiters).is_empty()).await;
    // The blocking publication outlives cancellation of the first worker.
    worker.abort();
    tokio::time::sleep(Duration::from_millis(250)).await;
    lock(&fake.hold).clear();
    let answer = tokio::time::timeout(Duration::from_secs(5), poll)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(answer, (200, receipt("raw.A", 1, 5)));
    assert_eq!(lock(&fake.calls).len(), 1);
    peer.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn restart_recovers_checking_and_the_same_id_after_final_ack_loss() {
    let (fixture, queue, fake) = setup();
    let id = id(&post(&queue, &fake, "raw.A", 1, 5).await);
    let (rev, mut pending) = queue.0.load("pending", "").unwrap();
    let mut orphan = pending.pop().unwrap();
    orphan.op.status = Status::Checking;
    assert!(queue.0.write(queue.0.store.at(rev), &orphan).unwrap());
    // Simulate exit after recording the claim, with no live source lock.
    let lose = Arc::new(AtomicBool::new(false));
    let store = Lossy(sqlite::Local::new(fixture.config.clone()), lose.clone());
    let other = Queue::with(fixture.config.clone(), Box::new(store));
    assert_eq!(
        post(&other, &fake, "raw.A", 1, 5).await,
        queued(&id, "checking")
    );
    lock(&fake.hold).insert("raw.A".into());
    let worker = start(&other, &fake);
    until(|| called(&fake, "raw.A", 1)).await;
    lose.store(true, SeqCst);
    let observed = other.clone();
    let operation = id.clone();
    let poll = tokio::spawn(async move { settled(&observed, &operation).await });
    until(|| !lock(&other.0.waiters).is_empty()).await;
    lock(&fake.hold).clear();
    let answer = tokio::time::timeout(Duration::from_secs(5), poll)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(answer, (200, receipt("raw.A", 1, 5)));
    assert_eq!(queue.poll(&all(), &id, 0).await, answer);
    assert_eq!(lock(&fake.calls).len(), 1);
    assert!(!lose.load(SeqCst));
    worker.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_synchronous_correction_releases_an_entire_long_chain() {
    let (_fixture, queue, fake) = setup();
    let refused = id(&post(&queue, &fake, "raw.A", 1, 13).await);
    let mut last = String::new();
    let n = ATTEMPTS as u64 + 3;
    for batch in 2..=n {
        last = id(&post(&queue, &fake, "raw.A", batch, 5).await);
    }
    let worker = start(&queue, &fake);
    assert_eq!(settled(&queue, &refused).await.0, 422);
    assert_eq!(lock(&fake.calls).len(), 1);
    let fixed = body("raw.A", 1, 7);
    let (code, _) = fake.publish(&all(), &fixed);
    assert_eq!(code, 200);
    queue.wake_after_sync();
    assert_eq!(settled(&queue, &last).await, (200, receipt("raw.A", n, 5)));
    assert_eq!(lock(&fake.calls).len(), n as usize + 1);
    assert_eq!(queue.poll(&all(), &refused, 0).await.0, 422);
    worker.abort();
}

struct Reads {
    store: sqlite::Local,
    ids: Arc<std::sync::atomic::AtomicUsize>,
}

impl Store for Reads {
    fn load(&self, filter: &str, value: &str) -> Result<(u64, Vec<Row>)> {
        if filter == "id" {
            self.ids.fetch_add(1, SeqCst);
        }
        self.store.load(filter, value)
    }

    fn put(&self, rev: u64, id: &str, key: &str, state: &str, body: &str) -> Result<bool> {
        self.store.put(rev, id, key, state, body)
    }
}

#[tokio::test]
async fn long_wait_uses_one_read_and_drops_the_subscription() {
    let (fixture, _, fake) = setup();
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let store = Reads {
        store: sqlite::Local::new(fixture.config.clone()),
        ids: count.clone(),
    };
    let queue = Queue::with(fixture.config.clone(), Box::new(store));
    let op = id(&post(&queue, &fake, "raw.A", 1, 5).await);
    assert_eq!(
        queue.wait(&all(), &op, Duration::from_millis(250)).await,
        queued(&op, "queued")
    );
    assert_eq!(count.load(SeqCst), 1);
    assert!(lock(&queue.0.waiters).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn correction_while_stopped_resumes_a_later_successor() {
    let (fixture, queue, fake) = setup();
    let rejected = id(&post(&queue, &fake, "raw.A", 1, 13).await);
    let worker = start(&queue, &fake);
    assert_eq!(settled(&queue, &rejected).await.0, 422);
    let successor = id(&post(&queue, &fake, "raw.A", 2, 7).await);
    assert_eq!(
        queue
            .wait(&all(), &successor, Duration::from_millis(150))
            .await,
        queued(&successor, "queued")
    );
    assert!(!called(&fake, "raw.A", 2));
    worker.abort();
    let _ = worker.await;
    // The synchronous POST committed but the process died before notifying.
    assert_eq!(fake.publish(&all(), &body("raw.A", 1, 3)).0, 200);
    let restarted = Queue::new(fixture.config.clone());
    let worker = start(&restarted, &fake);
    assert_eq!(
        settled(&restarted, &successor).await,
        (200, receipt("raw.A", 2, 7))
    );
    assert_eq!(restarted.poll(&all(), &rejected, 0).await.0, 422);
    worker.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn a_wrong_repeat_does_not_hide_the_original_synchronous_receipt() {
    let (_fixture, queue, fake) = setup();
    assert_eq!(fake.publish(&all(), &body("raw.A", 1, 3)).0, 200);
    let wrong = id(&post(&queue, &fake, "raw.A", 1, 7).await);
    let successor = id(&post(&queue, &fake, "raw.A", 2, 4).await);
    let worker = start(&queue, &fake);
    assert_eq!(settled(&queue, &wrong).await.0, 409);
    assert_eq!(
        settled(&queue, &successor).await,
        (200, receipt("raw.A", 2, 4))
    );
    assert_eq!(queue.poll(&all(), &wrong, 0).await.0, 409);
    worker.abort();
}

/// In-process store with the remote coordination policy. No Snowflake
/// credentials, network or filesystem watcher are involved.
#[derive(Default)]
struct Cloud {
    publisher: Fake,
    attempts: Mutex<Vec<(String, String, bool)>>,
    writer_conflict: AtomicBool,
}
impl BatchPublisher for Cloud {
    fn publish(&self, sources: &[String], body: &[u8]) -> (u16, Value) {
        self.publisher.publish(sources, body)
    }
    fn publish_claimed(
        &self,
        sources: &[String],
        body: &[u8],
        id: &str,
        token: &str,
        recovering: bool,
    ) -> (u16, Value) {
        lock(&self.attempts).push((id.into(), token.into(), recovering));
        self.publish(sources, body)
    }
    fn attempt_claimed(
        &self,
        sources: &[String],
        body: &[u8],
        id: &str,
        token: &str,
        recovering: bool,
    ) -> Result<(u16, Value), crate::server::batches::DeferredDraft> {
        if self.writer_conflict.load(SeqCst) {
            lock(&self.attempts).push((id.into(), token.into(), recovering));
            return Err(crate::server::batches::DeferredDraft(()));
        }
        Ok(self.publish_claimed(sources, body, id, token, recovering))
    }
}

fn cloud(fixture: &Fixture) -> Queue {
    let mut config = fixture.config.clone();
    config.profile = SchemaProfile::Snowflake;
    config.snowflake_queue = true;
    Queue::with(config, Box::new(sqlite::Local::new(fixture.config.clone())))
}

/// Pause the first terminal CAS while an in-flight heartbeat advances the
/// same queue revision. Publication has already returned its receipt.
struct PausedFinal {
    store: sqlite::Local,
    paused: Arc<AtomicBool>,
    resume: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl Store for PausedFinal {
    fn load(&self, filter: &str, value: &str) -> Result<(u64, Vec<Row>)> {
        self.store.load(filter, value)
    }

    fn put(&self, rev: u64, id: &str, key: &str, state: &str, body: &str) -> Result<bool> {
        if state == "published" && !self.paused.swap(true, SeqCst) {
            lock(&self.resume)
                .recv_timeout(Duration::from_secs(10))
                .map_err(|_| "test: heartbeat did not run")?;
        }
        self.store.put(rev, id, key, state, body)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn cloud_heartbeat_racing_completion_does_not_strand_the_next_batch() {
    let fixture = Fixture::new();
    let mut queue = cloud(&fixture);
    let paused = Arc::new(AtomicBool::new(false));
    let (release, resume) = std::sync::mpsc::channel();
    Arc::get_mut(&mut queue.0).unwrap().store = Box::new(PausedFinal {
        store: sqlite::Local::new(fixture.config.clone()),
        paused: paused.clone(),
        resume: Mutex::new(resume),
    });
    let publisher = Arc::new(Cloud::default());
    let first = id(&queue
        .submit(publisher.clone(), &all(), &body("raw.A", 1, 5))
        .await);
    let second = id(&queue
        .submit(publisher.clone(), &all(), &body("raw.A", 2, 6))
        .await);
    let (q, p) = (queue.clone(), publisher.clone());
    let worker = tokio::spawn(async move { q.run(p).await });
    until(|| paused.load(SeqCst)).await;
    assert!(!called(&publisher.publisher, "raw.A", 2));
    let (rev, rows) = queue.0.load("id", &first).unwrap();
    let token = &rows[0].op.claim.as_ref().unwrap().token;
    assert!(queue.0.renew(&first, token).unwrap());
    let (late_rev, late) = queue.0.load("id", &first).unwrap();
    assert!(late_rev > rev);
    assert_eq!(late[0].op.claim.as_ref().unwrap().token, *token);
    release.send(()).unwrap();

    // Neither GET nor the minute-long rescan may be needed for progress.
    until(|| called(&publisher.publisher, "raw.A", 2)).await;
    assert_eq!(settled(&queue, &first).await, (200, receipt("raw.A", 1, 5)));
    assert_eq!(
        settled(&queue, &second).await,
        (200, receipt("raw.A", 2, 6))
    );
    // A delayed renewal cannot resurrect the old claim.
    assert!(!queue.0.write(queue.0.store.at(late_rev), &late[0]).unwrap());
    assert!(!queue.0.renew(&first, token).unwrap());
    assert_eq!(
        *lock(&publisher.publisher.calls),
        [("raw.A".into(), 1), ("raw.A".into(), 2)]
    );
    worker.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn replacement_recovers_an_expired_cloud_claim_under_the_original_id() {
    let fixture = Fixture::new();
    let first = cloud(&fixture);
    let publisher = Arc::new(Cloud::default());
    assert_eq!(publisher.publish(&all(), &body("raw.A", 1, 5)).0, 200);
    let op = id(&first
        .submit(publisher.clone(), &all(), &body("raw.A", 2, 6))
        .await);

    // The old instance stopped during the check, before publication.
    let (rev, mut pending) = first.0.load("id", &op).unwrap();
    let mut orphan = pending.pop().unwrap();
    let old = uuid::Uuid::new_v4().simple().to_string();
    orphan.op.status = Status::Checking;
    orphan.op.claim = Some(Claim {
        owner: first.0.instance.clone(),
        until: 0,
        token: old.clone(),
    });
    assert!(first.0.write(first.0.store.at(rev), &orphan).unwrap());

    let next = cloud(&fixture);
    assert_eq!(next.poll(&all(), &op, 0).await, queued(&op, "checking"));
    lock(&publisher.publisher.hold).insert("raw.A".into());
    let (q, p) = (next.clone(), publisher.clone());
    let worker = tokio::spawn(async move { q.run(p).await });
    until(|| called(&publisher.publisher, "raw.A", 2)).await;
    assert!(!first.0.renew(&op, &old).unwrap());
    lock(&publisher.publisher.hold).clear();
    assert_eq!(settled(&next, &op).await, (200, receipt("raw.A", 2, 6)));
    let attempts = lock(&publisher.attempts);
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].0, op);
    assert_ne!(attempts[0].1, old);
    assert!(attempts[0].2);
    worker.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn rolled_back_reference_waits_for_peer_progress_without_revoking_the_writer() {
    let fixture = Fixture::new();
    let queue = cloud(&fixture);
    let publisher = Arc::new(Cloud::default());
    publisher.writer_conflict.store(true, SeqCst);
    let op = id(&queue
        .submit(publisher.clone(), &all(), &body("raw.A", 1, 5))
        .await);
    let (q, p) = (queue.clone(), publisher.clone());
    let worker = tokio::spawn(async move { q.run(p).await });
    until(|| {
        !lock(&publisher.attempts).is_empty()
            && queue.0.load("id", &op).unwrap().1[0].op.status == Status::Queued
    })
    .await;
    let old = lock(&publisher.attempts)[0].1.clone();
    assert!(!queue.0.renew(&op, &old).unwrap());
    // Neither long-poll hints nor an unrelated notification may bypass
    // the retry delay. The peer can now finish without a writer barrier.
    for _ in 0..3 {
        queue.wake_after_sync();
        assert_eq!(queue.poll(&all(), &op, 0).await, queued(&op, "queued"));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(lock(&publisher.attempts).len(), 1);
    publisher.writer_conflict.store(false, SeqCst);
    assert_eq!(
        queue.poll(&all(), &op, 20).await,
        (200, receipt("raw.A", 1, 5))
    );
    let attempts = lock(&publisher.attempts);
    assert_eq!(attempts.len(), 2);
    assert!(attempts
        .iter()
        .all(|(id, _, recovering)| id == &op && !recovering));
    assert_ne!(attempts[0].1, attempts[1].1);
    worker.abort();
}

/// Interrupt the checking -> queued CAS. Either a competing claim won
/// the revision or the write failed without a definitive response.
struct InterruptedDeferral {
    store: sqlite::Local,
    interrupted: Arc<AtomicBool>,
    replace: bool,
}

impl Store for InterruptedDeferral {
    fn load(&self, filter: &str, value: &str) -> Result<(u64, Vec<Row>)> {
        self.store.load(filter, value)
    }

    fn put(&self, rev: u64, id: &str, key: &str, state: &str, body: &str) -> Result<bool> {
        let next: Operation = serde_json::from_str(body).unwrap();
        if next.status == Status::Queued && !self.interrupted.load(SeqCst) {
            let (_, rows) = self.store.load("id", id)?;
            if let Some(row) = rows.first() {
                let mut current: Operation = serde_json::from_str(&row.3).unwrap();
                assert_eq!(current.status, Status::Checking);
                if self.replace {
                    current.claim = Some(Claim {
                        owner: "b".repeat(32),
                        until: 0,
                        token: "c".repeat(32),
                    });
                    assert!(self.store.put(
                        rev,
                        id,
                        key,
                        state,
                        &serde_json::to_string(&current).unwrap()
                    )?);
                    self.interrupted.store(true, SeqCst);
                    return Ok(false);
                }
                self.interrupted.store(true, SeqCst);
                return Err("unconfirmed queue update".into());
            }
        }
        self.store.put(rev, id, key, state, body)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn stale_or_unconfirmed_deferral_cannot_skip_a_recovery_barrier() {
    for replace in [true, false] {
        let fixture = Fixture::new();
        let mut queue = cloud(&fixture);
        let interrupted = Arc::new(AtomicBool::new(false));
        Arc::get_mut(&mut queue.0).unwrap().store = Box::new(InterruptedDeferral {
            store: sqlite::Local::new(fixture.config.clone()),
            interrupted: interrupted.clone(),
            replace,
        });
        let publisher = Arc::new(Cloud::default());
        publisher.writer_conflict.store(true, SeqCst);
        let op = id(&queue
            .submit(publisher.clone(), &all(), &body("raw.A", 1, 5))
            .await);
        let (q, p) = (queue.clone(), publisher.clone());
        let worker = tokio::spawn(async move { q.run(p).await });
        until(|| interrupted.load(SeqCst)).await;
        publisher.writer_conflict.store(false, SeqCst);
        assert_eq!(
            queue.poll(&all(), &op, 20).await,
            (200, receipt("raw.A", 1, 5))
        );
        let attempts = lock(&publisher.attempts);
        assert_eq!(attempts.len(), 2);
        assert!(!attempts[0].2 && attempts[1].2);
        worker.abort();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn cloud_recovery_is_also_required_after_503_on_the_same_instance() {
    let fixture = Fixture::new();
    let queue = cloud(&fixture);
    let publisher = Arc::new(Cloud::default());
    lock(&publisher.publisher.lose).insert(("raw.A".into(), 1));
    let op = id(&queue
        .submit(publisher.clone(), &all(), &body("raw.A", 1, 5))
        .await);
    let (q, p) = (queue.clone(), publisher.clone());
    let worker = tokio::spawn(async move { q.run(p).await });
    assert_eq!(
        queue.poll(&all(), &op, 20).await,
        (200, receipt("raw.A", 1, 5))
    );
    let attempts = lock(&publisher.attempts);
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0].0, op);
    assert_eq!(attempts[1].0, op);
    assert_ne!(attempts[0].1, attempts[1].1);
    assert!(!attempts[0].2 && attempts[1].2);
    assert_eq!(lock(&publisher.publisher.published).len(), 1);
    worker.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn cloud_poll_follows_a_live_claim_past_the_original_deadline() {
    let fixture = Fixture::new();
    let mut first = cloud(&fixture);
    Arc::get_mut(&mut first.0).unwrap().lease = Duration::from_secs(3);
    let other = cloud(&fixture);
    let publisher = Arc::new(Cloud::default());
    lock(&publisher.publisher.hold).insert("raw.A".into());
    let op = id(&first
        .submit(publisher.clone(), &all(), &body("raw.A", 1, 5))
        .await);
    let (q, p) = (first.clone(), publisher.clone());
    let a = tokio::spawn(async move { q.run(p).await });
    until(|| called(&publisher.publisher, "raw.A", 1)).await;
    let current = || {
        first.0.load("id", &op).unwrap().1[0]
            .op
            .claim
            .clone()
            .unwrap()
    };
    let before = current();
    let (q, p) = (other.clone(), publisher.clone());
    let b = tokio::spawn(async move { q.run(p).await });
    let observed = other.clone();
    let id = op.clone();
    let waiter = tokio::spawn(async move { observed.poll(&all(), &id, 20).await });
    until(|| !lock(&other.0.waiters).is_empty()).await;
    tokio::time::sleep(Duration::from_millis(4500)).await;
    let renewed = current();
    assert!(renewed.until > before.until);
    assert_eq!(renewed.token, before.token);
    assert_eq!(renewed.owner, before.owner);
    lock(&publisher.publisher.hold).clear();
    let answer = tokio::time::timeout(Duration::from_secs(12), waiter)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(answer, (200, receipt("raw.A", 1, 5)));
    assert_eq!(lock(&publisher.attempts).len(), 1);
    assert!(lock(&other.0.waiters).is_empty());
    a.abort();
    b.abort();
}

#[tokio::test]
async fn a_failed_cloud_poll_keeps_the_same_durable_attempt() {
    let (fixture, _, fake) = setup();
    let queue = cloud(&fixture);
    let op = id(&post(&queue, &fake, "raw.A", 1, 5).await);
    // Simulate a transient store outage without any external database.
    let file = fixture.config.journal.with_extension("queue.sqlite");
    let hidden = fixture.dir.join("offline");
    std::fs::rename(&file, &hidden).unwrap();
    assert_eq!(queue.poll(&all(), &op, 20).await, unavailable());
    assert!(lock(&queue.0.waiters).is_empty());
    std::fs::rename(&hidden, &file).unwrap();
    assert_eq!(queue.poll(&all(), &op, 0).await, queued(&op, "queued"));
    let publisher = Arc::new(Cloud::default());
    let (q, p) = (queue.clone(), publisher.clone());
    let worker = tokio::spawn(async move { q.run(p).await });
    assert_eq!(settled(&queue, &op).await, (200, receipt("raw.A", 1, 5)));
    let attempts = lock(&publisher.attempts);
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].0, op);
    worker.abort();
}

#[tokio::test]
async fn only_an_explicitly_disabled_cloud_queue_skips_the_sync_check() {
    let (fixture, _, fake) = setup();
    let first = cloud(&fixture);
    let request = body("raw.A", 1, 5);
    let op = id(&post(&first, &fake, "raw.A", 1, 5).await);
    // No earlier load or worker startup in this process.
    let cold = cloud(&fixture);
    assert!(cold.unfinished(&all(), &request).unwrap());
    assert_eq!(cold.poll(&all(), &op, 0).await, queued(&op, "queued"));
    let mut legacy = cloud(&fixture);
    Arc::get_mut(&mut legacy.0).unwrap().config.snowflake_queue = false;
    std::fs::remove_file(&fixture.config.journal).unwrap();
    assert!(cloud(&fixture).unfinished(&all(), &request).is_err());
    assert!(!legacy.unfinished(&all(), &request).unwrap());
    assert_eq!(legacy.poll(&all(), &op, 0).await, unavailable());
    assert_eq!(post(&legacy, &fake, "raw.A", 1, 5).await, unavailable());
    tokio::time::timeout(Duration::from_secs(1), legacy.run(fake))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn all_waiters_on_one_attempt_get_its_original_outcome() {
    for (rows, code) in [(5, 200), (13, 422)] {
        let (_fixture, queue, fake) = setup();
        lock(&fake.hold).insert("raw.A".into());
        let op = id(&post(&queue, &fake, "raw.A", 1, rows).await);
        let worker = start(&queue, &fake);
        until(|| called(&fake, "raw.A", 1)).await;
        let polls = [0, 1].map(|_| {
            let (q, id) = (queue.clone(), op.clone());
            tokio::spawn(async move { q.poll(&all(), &id, 20).await })
        });
        until(|| {
            lock(&queue.0.waiters)
                .get(&op)
                .is_some_and(|s| s.receiver_count() == 2)
        })
        .await;
        lock(&fake.hold).clear();
        let outcomes = tokio::time::timeout(Duration::from_secs(5), async {
            let [a, b] = polls;
            (a.await.unwrap(), b.await.unwrap())
        })
        .await
        .unwrap();
        assert_eq!(outcomes.0 .0, code);
        assert_eq!(outcomes.0, outcomes.1);
        assert!(lock(&queue.0.waiters).is_empty());
        assert_eq!(queue.poll(&all(), &op, 0).await, outcomes.0);
        worker.abort();
    }
}
