//! Ordered publication. Never hold a queue transaction across a publisher
//! call. The SQLite source lock, including the final CAS, lives entirely in
//! the blocking job so cancellation of an HTTP task cannot abandon its work.
use super::*;
use tokio::{task::JoinSet, time::sleep_until};

/// Runs with the blocking publication job. Cancelling an HTTP waiter or
/// its task cannot stop the heartbeat of a still executing publisher.
struct Renewal(tokio::task::JoinHandle<()>);

impl Drop for Renewal {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Heads {
    rev: u64,
    ready: Vec<Entry>,
    pending: HashSet<String>,
    observing: bool,
}

impl Shared {
    fn delay(&self, attempt: u32) -> Duration {
        let delay = backoff(attempt);
        match self.config.profile {
            SchemaProfile::Snowflake => delay.max(Duration::from_secs(5)),
            SchemaProfile::Sqlite => delay,
        }
    }

    /// One runnable head per source, with the smallest pending batch of
    /// each generation taking precedence. A refused head leaves its immediate
    /// successor queued. The rest of the chain is blocked by that successor.
    fn heads(&self, publisher: &impl BatchPublisher) -> Result<Heads> {
        let (rev, pending) = self.load("pending", "")?;
        let mut chains: BTreeMap<(&str, &str), &Entry> = BTreeMap::new();
        let mut ids = HashSet::new();
        for entry in &pending {
            self.announce(entry);
            ids.insert(entry.id.clone());
            let request = &entry.op.request;
            let chain = (request.source.as_str(), request.generation.as_str());
            let head = chains.entry(chain).or_insert(entry);
            if request.batch_id < head.op.request.batch_id {
                *head = entry;
            }
        }
        if self.config.profile == SchemaProfile::Snowflake {
            lock(&self.known).clone_from(&ids);
        }
        // An external commit may have removed the operation from pending.
        // Refresh just the active subscribers, never in the long-poll loop.
        let missing: Vec<_> = lock(&self.waiters)
            .keys()
            .filter(|id| !ids.contains(*id))
            .cloned()
            .collect();
        for id in missing {
            if let Some(result) = self.lookup(&id)?.first() {
                self.announce(result);
            }
        }
        let mut ready: BTreeMap<&str, &Entry> = BTreeMap::new();
        let mut observing = false;
        'chain: for entry in chains.into_values() {
            if let Some(claim) = &entry.op.claim {
                if claim.owner != self.instance && claim.until > crate::server::scheduler::now()? {
                    observing |= !lock(&self.waiters).is_empty();
                    continue;
                }
            }
            if self.allowed(&entry.op.request.source).is_empty() {
                continue;
            }
            for &batch in &entry.op.after {
                let request = &entry.op.request;
                let key = key_at(request, batch);
                if !self
                    .load("key", &key)?
                    .1
                    .iter()
                    .any(|e| e.op.status == Status::Published)
                    && !publisher.confirmed(&request.source, &request.generation, batch)
                {
                    continue 'chain;
                }
            }
            let head = ready.entry(&entry.op.request.source).or_insert(entry);
            if entry.op.order < head.op.order {
                *head = entry;
            }
        }
        let mut ready: Vec<_> = ready.into_values().cloned().collect();
        ready.sort_by_key(|e| e.op.order);
        Ok(Heads {
            rev,
            ready,
            pending: ids,
            observing,
        })
    }

    /// A predecessor may have arrived after the worker chose a head. Claim
    /// only against the revision for which we actually checked the ordering.
    fn claim(
        &self,
        mut rev: u64,
        mut head: Entry,
        publisher: &impl BatchPublisher,
    ) -> Result<Option<(Entry, bool)>> {
        for _ in 0..ATTEMPTS {
            let recovering = head.op.status == Status::Checking;
            head.op.status = Status::Checking;
            if self.config.profile == SchemaProfile::Snowflake {
                head.op.claim = Some(Claim {
                    owner: self.instance.clone(),
                    until: crate::server::scheduler::now()?.saturating_add(self.lease.as_secs()),
                    token: uuid::Uuid::new_v4().simple().to_string(),
                });
            }
            if self.write(self.store.at(rev), &head)? {
                return Ok(Some((head, recovering)));
            }
            let fresh = self.heads(publisher)?;
            let Some(current) = fresh.ready.into_iter().find(|e| e.id == head.id) else {
                return Ok(None);
            };
            rev = fresh.rev;
            head = current;
        }
        Err("queue: busy".into())
    }

    pub(super) fn renew(&self, id: &str, token: &str) -> Result<bool> {
        for _ in 0..ATTEMPTS {
            let (snapshot, mut entries) = self.observe("id", id, None)?;
            let [entry] = entries.as_mut_slice() else {
                return Ok(false);
            };
            let Some(claim) = &mut entry.op.claim else {
                return Ok(false);
            };
            if claim.token != token {
                return Ok(false);
            }
            claim.until = crate::server::scheduler::now()?.saturating_add(self.lease.as_secs());
            if self.write(snapshot, entry)? {
                return Ok(true);
            }
        }
        Err("queue: busy".into())
    }

    fn heartbeat(self: &Arc<Self>, entry: &Entry) -> Option<Renewal> {
        let token = entry.op.claim.as_ref()?.token.clone();
        let id = entry.id.clone();
        let queue = Queue(self.clone());
        Some(Renewal(tokio::spawn(async move {
            loop {
                tokio::time::sleep(queue.0.lease / 3).await;
                let (id, token) = (id.clone(), token.clone());
                // Retry a transient outage at the same bounded cadence.
                // If another worker took over, its token fences this writer.
                if let Ok(false) = queue.blocking(move |s| s.renew(&id, &token)).await {
                    break;
                }
            }
        })))
    }

    fn settle(&self, work: &Entry, status: Status, reply: Option<(u16, Value)>) -> Result<()> {
        for _ in 0..ATTEMPTS {
            let (snapshot, found) = if status == Status::Failed {
                self.observe("pending", "", None)?
            } else {
                self.observe("id", &work.id, None)?
            };
            let Some(entry) = found.iter().find(|e| e.id == work.id) else {
                return Ok(());
            };
            if entry.op.reply.is_some()
                || entry.op.claim.as_ref().map(|c| &c.token)
                    != work.op.claim.as_ref().map(|c| &c.token)
            {
                self.announce(entry);
                return Ok(());
            }
            // Mark only the nearest pending successor. This also handles a
            // queue longer than the CAS retry limit without republishing.
            let successor = found
                .iter()
                .filter(|s| follows(s, entry))
                .min_by_key(|s| s.op.request.batch_id)
                .filter(|s| !s.op.after.contains(&entry.op.request.batch_id));
            if let Some(successor) = successor {
                let mut next = successor.clone();
                next.op.after.push(entry.op.request.batch_id);
                self.write(snapshot, &next)?;
                continue;
            }
            let mut next = entry.clone();
            next.op.status = status;
            next.op.claim = None;
            next.op.reply = reply.clone();
            match self.persist(snapshot, &next)? {
                Written::Confirmed => return Ok(()),
                // A missing acknowledgement followed by a different
                // stored claim is not permission to clear that claim.
                // Let the next pass recover the observed operation.
                Written::Advanced(_) if status == Status::Queued => return Ok(()),
                Written::Advanced(_) | Written::Stale => {}
            }
        }
        Err("queue: busy".into())
    }

    fn process<P: BatchPublisher>(
        self: &Arc<Self>,
        publisher: &P,
        rev: u64,
        head: Entry,
    ) -> Result<bool> {
        let _guard = if self.config.profile == SchemaProfile::Sqlite {
            let Some(lock) = sqlite::acquire(&self.config, &head.op.request.source)? else {
                return Ok(false);
            };
            Some(lock)
        } else {
            None
        };
        let Some((entry, recovering)) = self.claim(rev, head, publisher)? else {
            return Ok(true);
        };
        let sources = self.allowed(&entry.op.request.source);
        let body = serde_json::to_vec(&entry.op.request).map_err(|_| "queue: invalid request")?;
        let _renewal = self.heartbeat(&entry);
        let reply = if let Some(claim) = &entry.op.claim {
            match publisher.attempt_claimed(&sources, &body, &entry.id, &claim.token, recovering) {
                Ok(reply) => reply,
                Err(_) => {
                    // This exact claim proved that no writes survived.
                    // Keep the usual retry delay, but
                    // don't advance the shared revision on retry: that
                    // could abort the very history we're waiting for.
                    self.settle(&entry, Status::Queued, None)?;
                    return Ok(false);
                }
            }
        } else {
            publisher.publish(&sources, &body)
        };
        let status = match reply.0 {
            200 => {
                WAKE.notify_one();
                Status::Published
            }
            409 | 422 => Status::Failed,
            _ => return Ok(false),
        };
        self.settle(&entry, status, Some(reply))?;
        Ok(true)
    }
}

impl Queue {
    /// A synchronous retry of a pending async request must not issue its
    /// own definitive refusal while that request can still commit.
    pub(in crate::server) fn unfinished(&self, sources: &[String], body: &[u8]) -> Result<bool> {
        if !self.0.enabled() {
            return Ok(false);
        }
        let Some(request) = PublishRequest::parse(body) else {
            return Ok(false);
        };
        if !sources.contains(&request.source) {
            return Ok(false);
        }
        let (_, found) = self.0.load("key", &fingerprint(&request))?;
        Ok(found.iter().any(|e| e.op.reply.is_none()))
    }

    /// A hint only: the worker also checks the actual predecessor receipt
    /// after a restart or missed notification. Sync mode needs no queue DML.
    pub(in crate::server) fn wake_after_sync(&self) {
        if self.0.enabled() {
            self.0.signal.notify_one();
        }
    }

    /// Recover at startup. SQLite observes other processes' commits through
    /// the filesystem, with a slow fallback on systems without a watcher.
    pub async fn run<P: BatchPublisher>(&self, publisher: Arc<P>) {
        if !self.0.enabled() {
            return;
        }
        let local = self.0.config.profile == SchemaProfile::Sqlite;
        let watcher = if local {
            sqlite::subscribe(&self.0.config, self.0.signal.clone()).ok()
        } else {
            None
        };
        let mut tasks = JoinSet::new();
        let mut busy = HashSet::new();
        let mut retry: HashMap<String, (Instant, u32)> = HashMap::new();
        let mut outage = 0;
        loop {
            let now = Instant::now();
            let mut wake = None;
            let reader = publisher.clone();
            match self.blocking(move |s| s.heads(&*reader)).await {
                Err(_) => {
                    outage += 1;
                    wake = Some(Instant::now() + self.0.delay(outage));
                }
                Ok(Heads {
                    rev,
                    ready,
                    pending,
                    observing,
                }) => {
                    outage = 0;
                    retry.retain(|id, _| pending.contains(id));
                    if observing {
                        // Only remote claims need a shared rescan during a
                        // long poll. All waiting requests share this scan.
                        wake = Some(Instant::now() + Duration::from_secs(4));
                    } else if !pending.is_empty() || watcher.is_none() {
                        wake = Some(Instant::now() + RESCAN);
                    }
                    for head in ready {
                        let source = head.op.request.source.clone();
                        if busy.contains(&source) || busy.len() >= PARALLEL {
                            continue;
                        }
                        if let Some(&(at, _)) = retry.get(&head.id).filter(|r| r.0 > now) {
                            wake = Some(wake.map_or(at, |w: Instant| w.min(at)));
                            continue;
                        }
                        busy.insert(source.clone());
                        let (queue, publisher, id) =
                            (self.clone(), publisher.clone(), head.id.clone());
                        tasks.spawn(async move {
                            // A panic is an indeterminate outcome, not a stuck source.
                            let done = queue
                                .blocking(move |s| s.process(&*publisher, rev, head))
                                .await
                                .unwrap_or(false);
                            (source, id, done)
                        });
                    }
                }
            }
            tokio::select! {
                _ = self.0.signal.notified() => {}
                Some(Ok((source, id, done))) = tasks.join_next() => {
                    busy.remove(&source);
                    if done {
                        retry.remove(&id);
                    } else {
                        let attempt = retry.get(&id).map_or(0, |r| r.1) + 1;
                        retry.insert(id, (Instant::now() + self.0.delay(attempt), attempt));
                    }
                }
                _ = sleep_until(wake.unwrap_or(now)), if wake.is_some() => {}
            }
        }
    }
}
