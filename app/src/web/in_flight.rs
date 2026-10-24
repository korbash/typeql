//! Share concurrent work, never completed responses. The actor owns both Lua
//! contexts; dropping a subscriber removes queued work and its captured buffers.
use super::{code::Contexts, ApiError, ApiResult};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Condvar, Mutex},
};
use tokio::sync::watch;
type Action = Box<dyn FnOnce(&mut Contexts) -> ApiResult<Value> + Send>;
struct Work {
    users: usize,
    started: bool,
    counted: bool,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    result: watch::Sender<Option<ApiResult<Value>>>,
}
#[derive(Default)]
struct State {
    active: HashMap<String, Arc<Mutex<Work>>>,
    pending: VecDeque<Job>,
    count: usize,
    closed: bool,
    busy: HashSet<String>,
    contexts: HashMap<String, (Arc<Mutex<Contexts>>, std::time::Instant)>,
}
struct Job {
    key: String,
    work: Arc<Mutex<Work>>,
    action: Action,
    context: String,
    contexts: Arc<Mutex<Contexts>>,
}
#[derive(Clone)]
pub struct Queue {
    state: Arc<(Mutex<State>, Condvar)>,
    thread: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>>,
    settings: super::settings::Settings,
    explorer: crate::protocol::Explorer,
}
struct Subscriber {
    state: Arc<(Mutex<State>, Condvar)>,
    key: String,
    work: Arc<Mutex<Work>>,
}
impl Drop for Subscriber {
    fn drop(&mut self) {
        let mut state = self.state.0.lock().unwrap();
        let mut work = self.work.lock().unwrap();
        work.users -= 1;
        if work.users == 0 && !work.started {
            if work.counted {
                state.count -= 1;
                work.counted = false;
            }
            if state
                .active
                .get(&self.key)
                .is_some_and(|w| Arc::ptr_eq(w, &self.work))
            {
                state.active.remove(&self.key);
            }
            // Release large editor buffers immediately while the head request
            // is still running, rather than retaining cancelled mailbox entries.
            state
                .pending
                .retain(|job| !Arc::ptr_eq(&job.work, &self.work));
        }
    }
}
impl Drop for Queue {
    fn drop(&mut self) {
        if Arc::strong_count(&self.thread) == 1 {
            self.stop();
        }
    }
}
impl Queue {
    pub fn new(contexts: Contexts) -> Self {
        let state = Arc::new((Mutex::new(State::default()), Condvar::new()));
        let settings = contexts.settings.clone();
        let explorer = contexts.explorer.clone();
        state.0.lock().unwrap().contexts.insert(
            "disk".into(),
            (Arc::new(Mutex::new(contexts)), std::time::Instant::now()),
        );
        let mut threads = Vec::new();
        for _ in 0..4 {
            let owner = state.clone();
            let thread = std::thread::Builder::new()
                .name("typeql-requests".into())
                .spawn(move || loop {
                    let job = {
                        let mut state = owner.0.lock().unwrap();
                        let job = loop {
                            if let Some(index) = state
                                .pending
                                .iter()
                                .position(|job| !state.busy.contains(&job.context))
                            {
                                let job = state.pending.remove(index).unwrap();
                                state.busy.insert(job.context.clone());
                                break Some(job);
                            }
                            if state.closed {
                                break None;
                            }
                            state = owner.1.wait(state).unwrap();
                        };
                        let Some(job) = job else {
                            break;
                        };
                        job.work.lock().unwrap().started = true;
                        job
                    };
                    let result = {
                        let mut contexts = job.contexts.lock().unwrap();
                        contexts.set_cancellation(job.work.lock().unwrap().cancel.clone());
                        (job.action)(&mut contexts)
                    };
                    let mut state = owner.0.lock().unwrap();
                    state.busy.remove(&job.context);
                    owner.1.notify_all();
                    let mut work = job.work.lock().unwrap();
                    if work.counted {
                        state.count -= 1;
                        work.counted = false;
                    }
                    if state
                        .active
                        .get(&job.key)
                        .is_some_and(|w| Arc::ptr_eq(w, &job.work))
                    {
                        state.active.remove(&job.key);
                    }
                    work.result.send_replace(Some(result));
                })
                .expect("request actor");
            threads.push(thread);
        }
        Self {
            state,
            thread: Arc::new(Mutex::new(threads)),
            settings,
            explorer,
        }
    }
    fn stop(&self) {
        let mut state = self.state.0.lock().unwrap();
        state.closed = true;
        for work in state.active.values() {
            work.lock()
                .unwrap()
                .cancel
                .store(true, std::sync::atomic::Ordering::Release);
        }
        while let Some(job) = state.pending.pop_front() {
            let mut work = job.work.lock().unwrap();
            if work.counted {
                state.count -= 1;
                work.counted = false;
            }
            work.result
                .send_replace(Some(Err(ApiError::new(499, "Запрос отменён"))));
            state.active.remove(&job.key);
        }
        self.state.1.notify_all();
    }
    pub async fn close(&self) {
        self.stop();
        let threads = std::mem::take(&mut *self.thread.lock().unwrap());
        let _ = tokio::task::spawn_blocking(move || {
            for thread in threads {
                let _ = thread.join();
            }
        })
        .await;
    }
    pub async fn run(
        &self,
        key: String,
        action: impl FnOnce(&mut Contexts) -> ApiResult<Value> + Send + 'static,
    ) -> ApiResult<Value> {
        self.run_context("disk".into(), key, action).await
    }
    pub async fn run_context(
        &self,
        context: String,
        key: String,
        action: impl FnOnce(&mut Contexts) -> ApiResult<Value> + Send + 'static,
    ) -> ApiResult<Value> {
        let key = format!("{}:{key}", serde_json::json!(context));
        let (subscriber, mut receiver) = {
            let mut state = self.state.0.lock().unwrap();
            if state.closed {
                return Err(ApiError::new(499, "Запрос отменён"));
            }
            let work = if let Some(work) = state.active.get(&key) {
                work.clone()
            } else {
                if state.count >= 64 {
                    return Err(ApiError::new(429, "LSP занят. Повторите запрос."));
                }
                if !state.contexts.contains_key(&context) {
                    if state.contexts.len() >= 64 {
                        let idle = state
                            .contexts
                            .iter()
                            .filter(|(_, (contexts, _))| Arc::strong_count(contexts) == 1)
                            .min_by_key(|(_, (_, used))| *used)
                            .map(|(key, _)| key.clone());
                        if let Some(idle) = idle {
                            state.contexts.remove(&idle);
                        } else {
                            return Err(ApiError::new(429, "Too many active editor contexts"));
                        }
                    }
                    state.contexts.insert(
                        context.clone(),
                        (
                            Arc::new(Mutex::new(Contexts::new(
                                self.settings.clone(),
                                self.explorer.clone(),
                            ))),
                            std::time::Instant::now(),
                        ),
                    );
                }
                let (contexts, used) = state.contexts.get_mut(&context).unwrap();
                *used = std::time::Instant::now();
                let contexts = contexts.clone();
                let (result, _) = watch::channel(None);
                let work = Arc::new(Mutex::new(Work {
                    users: 0,
                    started: false,
                    counted: true,
                    cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                    result,
                }));
                state.count += 1;
                state.active.insert(key.clone(), work.clone());
                state.pending.push_back(Job {
                    key: key.clone(),
                    work: work.clone(),
                    action: Box::new(action),
                    context,
                    contexts,
                });
                self.state.1.notify_one();
                work
            };
            let receiver = {
                let mut w = work.lock().unwrap();
                w.users += 1;
                w.result.subscribe()
            };
            (
                Subscriber {
                    state: self.state.clone(),
                    key,
                    work,
                },
                receiver,
            )
        };
        loop {
            if let Some(result) = receiver.borrow().clone() {
                drop(subscriber);
                return result;
            }
            receiver
                .changed()
                .await
                .map_err(|_| ApiError::new(503, "LSP остановлен"))?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Explorer;
    use crate::web::settings::Settings;
    use std::sync::mpsc;
    use std::{
        path::Path,
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };
    fn queue() -> Queue {
        let settings =
            Settings::with_environment(Path::new("/tmp/typeql-queue"), HashMap::new()).unwrap();
        Queue::new(Contexts::new(
            settings,
            Explorer {
                access_token: None,
                url: "http://localhost:4310".into(),
                directory: "/tmp/previews".into(),
            },
        ))
    }
    #[tokio::test]
    async fn a_busy_client_does_not_occupy_another_clients_queue() {
        let queue = queue();
        let (began, mut started) = tokio::sync::mpsc::channel(1);
        let (release, gate) = mpsc::channel();
        let q = queue.clone();
        let slow = tokio::spawn(async move {
            q.run_context("agent".into(), "slow".into(), move |_| {
                began.blocking_send(()).unwrap();
                gate.recv().unwrap();
                Ok(Value::Null)
            })
            .await
        });
        started.recv().await.unwrap();
        let fast = tokio::time::timeout(
            Duration::from_millis(250),
            queue.run_context("editor".into(), "hover".into(), |_| {
                Ok(serde_json::json!(7))
            }),
        )
        .await;
        release.send(()).unwrap();
        slow.await.unwrap().unwrap();
        assert_eq!(fast.unwrap().unwrap(), 7);
        queue.close().await;
    }
    #[tokio::test]
    async fn cancellation_retains_started_work_and_removes_queued_work() {
        let queue = queue();
        let count = Arc::new(AtomicUsize::new(0));
        let (began, mut started) = tokio::sync::mpsc::channel(1);
        let (release, gate) = mpsc::channel();
        let q = queue.clone();
        let calls = count.clone();
        let first = tokio::spawn(async move {
            q.run("running".into(), move |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                began.blocking_send(()).unwrap();
                gate.recv().unwrap();
                Ok(serde_json::json!(1))
            })
            .await
        });
        started.recv().await.unwrap();
        for i in 0..100 {
            let q = queue.clone();
            let request = tokio::spawn(async move {
                q.run(format!("discarded{i}"), |_| {
                    panic!("cancelled work executed")
                })
                .await
            });
            tokio::task::yield_now().await;
            request.abort();
            let _ = request.await;
        }
        first.abort();
        let _ = first.await;
        let q = queue.clone();
        let joined = tokio::spawn(async move {
            q.run("running".into(), |_| panic!("running work was restarted"))
                .await
        });
        tokio::task::yield_now().await;
        let q = queue.clone();
        let next =
            tokio::spawn(async move { q.run("next".into(), |_| Ok(serde_json::json!(2))).await });
        release.send(()).unwrap();
        assert_eq!(joined.await.unwrap().unwrap(), 1);
        assert_eq!(next.await.unwrap().unwrap(), 2);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert_eq!(
            queue
                .run("running".into(), |_| Ok(serde_json::json!(3)))
                .await
                .unwrap(),
            3,
            "completed responses must not be cached"
        );
    }
    #[tokio::test]
    async fn subscribers_share_queue_capacity_and_other_subscribers_survive() {
        let queue = queue();
        let (release, gate) = mpsc::channel();
        let (began, mut started) = tokio::sync::mpsc::channel(1);
        let q = queue.clone();
        let head = tokio::spawn(async move {
            q.run("head".into(), move |_| {
                began.blocking_send(()).unwrap();
                gate.recv().unwrap();
                Ok(Value::Null)
            })
            .await
        });
        started.recv().await.unwrap();
        let mut subscribers = Vec::new();
        for _ in 0..100 {
            let q = queue.clone();
            subscribers.push(tokio::spawn(async move {
                q.run("same".into(), |_| Ok(serde_json::json!(7))).await
            }));
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        for subscriber in subscribers.iter().take(99) {
            subscriber.abort();
        }
        let mut pending = Vec::new();
        for i in 0..62 {
            let q = queue.clone();
            pending.push(tokio::spawn(async move {
                q.run(format!("unique{i}"), |_| Ok(Value::Null)).await
            }));
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(
            queue
                .run("overflow".into(), |_| Ok(Value::Null))
                .await
                .unwrap_err()
                .status,
            429
        );
        release.send(()).unwrap();
        head.await.unwrap().unwrap();
        assert_eq!(subscribers.pop().unwrap().await.unwrap().unwrap(), 7);
        for request in pending {
            request.await.unwrap().unwrap();
        }
    }
}
