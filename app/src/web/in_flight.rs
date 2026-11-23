//! Share in-flight HTTP work for the same saved revision and pending hashes.
//! The workspace owner decides which rebuild each request must await.
use super::{code::Contexts, ApiError, ApiResult};
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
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
}
struct Job {
    key: String,
    work: Arc<Mutex<Work>>,
    action: Action,
}
#[derive(Clone)]
pub struct Queue {
    state: Arc<(Mutex<State>, Condvar)>,
    thread: Arc<Mutex<Option<std::thread::JoinHandle<()>>>>,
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
        if work.users != 0 || work.result.borrow().is_some() {
            return;
        }
        work.cancel
            .store(true, std::sync::atomic::Ordering::Release);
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
        if !work.started {
            // Release cancelled queued work while the head request runs.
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
    pub fn new(mut contexts: Contexts) -> Self {
        let state = Arc::new((Mutex::new(State::default()), Condvar::new()));
        let owner = state.clone();
        let thread = std::thread::Builder::new()
            .name("typeql-requests".into())
            .spawn(move || loop {
                let job = {
                    let mut state = owner.0.lock().unwrap();
                    let job = loop {
                        if let Some(job) = state.pending.pop_front() {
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
                let result = crate::saved::catch_request_panic("Web request", || {
                    contexts.set_cancellation(job.work.lock().unwrap().cancel.clone());
                    (job.action)(&mut contexts)
                })
                .unwrap_or_else(|error| {
                    contexts.workspace = Default::default();
                    Err(ApiError::internal(error))
                });
                let mut state = owner.0.lock().unwrap();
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
        Self {
            state,
            thread: Arc::new(Mutex::new(Some(thread))),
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
        let thread = self.thread.lock().unwrap().take();
        if let Some(thread) = thread {
            let _ = tokio::task::spawn_blocking(move || thread.join()).await;
        }
    }
    pub async fn run(
        &self,
        key: String,
        action: impl FnOnce(&mut Contexts) -> ApiResult<Value> + Send + 'static,
    ) -> ApiResult<Value> {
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
    async fn concurrent_clients_share_the_workspace_queue() {
        let queue = queue();
        let (began, mut started) = tokio::sync::mpsc::channel(1);
        let (release, gate) = mpsc::channel();
        let q = queue.clone();
        let slow = tokio::spawn(async move {
            q.run("slow".into(), move |_| {
                began.blocking_send(()).unwrap();
                gate.recv().unwrap();
                Ok(Value::Null)
            })
            .await
        });
        started.recv().await.unwrap();
        let q = queue.clone();
        let next =
            tokio::spawn(async move { q.run("hover".into(), |_| Ok(serde_json::json!(7))).await });
        tokio::task::yield_now().await;
        assert!(!next.is_finished());
        release.send(()).unwrap();
        slow.await.unwrap().unwrap();
        assert_eq!(next.await.unwrap().unwrap(), 7);
        queue.close().await;
    }
    #[tokio::test]
    async fn panicking_job_releases_capacity_and_answers_all_waiters() {
        let queue = queue();
        let (began, mut started) = tokio::sync::mpsc::channel(1);
        let (release, gate) = mpsc::channel();
        let q = queue.clone();
        let first = tokio::spawn(async move {
            q.run("same".into(), move |_| {
                began.blocking_send(()).unwrap();
                gate.recv().unwrap();
                panic!("injected web job panic");
            })
            .await
        });
        started.recv().await.unwrap();
        let q = queue.clone();
        let second = tokio::spawn(async move {
            q.run("same".into(), |_| panic!("coalesced job ran twice"))
                .await
        });
        tokio::time::timeout(Duration::from_secs(3), async {
            while queue.state.0.lock().unwrap().active["same"]
                .lock()
                .unwrap()
                .users
                != 2
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        release.send(()).unwrap();
        for result in [first, second] {
            let error = tokio::time::timeout(Duration::from_secs(1), result)
                .await
                .expect("panicking action left its subscriber waiting")
                .unwrap()
                .unwrap_err();
            assert_eq!(error.status, 500);
            assert_eq!(error.message, "Не удалось обработать запрос");
        }
        assert_eq!(queue.state.0.lock().unwrap().count, 0);
        assert_eq!(
            queue
                .run("same".into(), |_| Ok(serde_json::json!(8)))
                .await
                .unwrap(),
            8
        );
        queue.close().await;
    }

    #[tokio::test]
    async fn last_subscriber_cancels_started_and_queued_work() {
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
            let request = queue.run(format!("discarded{i}"), |_| {
                panic!("cancelled work executed")
            });
            let mut request = Box::pin(request);
            std::future::poll_fn(|cx| {
                use std::future::Future;
                assert!(request.as_mut().poll(cx).is_pending());
                std::task::Poll::Ready(())
            })
            .await;
        }
        let running = queue.state.0.lock().unwrap().active["running"].clone();
        first.abort();
        let _ = first.await;
        let cancelled = running.lock().unwrap().cancel.load(Ordering::Acquire);
        let empty = {
            let state = queue.state.0.lock().unwrap();
            state.active.is_empty() && state.pending.is_empty()
        };
        release.send(()).unwrap();
        assert!(cancelled, "the running work never received cancellation");
        assert!(empty, "the cancelled work still accepts new subscribers");
        assert_eq!(
            queue
                .run("running".into(), |_| Ok(serde_json::json!(2)))
                .await
                .unwrap(),
            2
        );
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
    async fn dropping_one_of_two_subscribers_keeps_the_running_job() {
        let queue = queue();
        let (began, mut started) = tokio::sync::mpsc::channel(1);
        let (release, gate) = mpsc::channel();
        let q = queue.clone();
        let first = tokio::spawn(async move {
            q.run("same".into(), move |_| {
                began.blocking_send(()).unwrap();
                gate.recv().unwrap();
                Ok(serde_json::json!(7))
            })
            .await
        });
        started.recv().await.unwrap();
        let mut second =
            Box::pin(queue.run("same".into(), |_| panic!("running work was restarted")));
        std::future::poll_fn(|cx| {
            use std::future::Future;
            assert!(second.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        let running = queue.state.0.lock().unwrap().active["same"].clone();
        first.abort();
        let _ = first.await;
        let cancelled = running.lock().unwrap().cancel.load(Ordering::Acquire);
        release.send(()).unwrap();
        assert!(!cancelled);
        assert_eq!(second.await.unwrap(), 7);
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
