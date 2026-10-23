//! Keep only redb's page cache between commands. A waiting process can always
//! acquire the store after the current command; no lease is stolen by time.
use redb::{Database, ReadOnlyDatabase, ReadTransaction, ReadableDatabase, WriteTransaction};
use std::{
    fs::File,
    path::PathBuf,
    sync::{Arc, Condvar, Mutex},
    thread::JoinHandle,
    time::Duration,
};
pub(super) enum Handle {
    Reader(ReadOnlyDatabase),
    Writer(Database),
}
impl Handle {
    pub(super) fn begin_read(&self) -> Result<ReadTransaction, redb::TransactionError> {
        match self {
            Self::Reader(db) => db.begin_read(),
            Self::Writer(db) => db.begin_read(),
        }
    }
    pub(super) fn begin_write(&self) -> Result<WriteTransaction, redb::TransactionError> {
        match self {
            Self::Writer(db) => db.begin_write(),
            Self::Reader(_) => unreachable!("read-only handle must upgrade under the SDK lock"),
        }
    }
    pub(super) fn read_only(&self) -> bool {
        matches!(self, Self::Reader(_))
    }
}
struct State {
    value: Option<(Handle, File)>,
    stop: bool,
}
pub(super) struct Idle {
    state: Arc<(Mutex<State>, Condvar)>,
    thread: Option<JoinHandle<()>>,
    path: PathBuf,
}
impl Idle {
    #[cfg(test)]
    pub(super) fn state_is_parked(&self) -> bool {
        self.state.0.lock().unwrap().value.is_some()
    }
    pub(super) fn new(path: PathBuf) -> Result<Self, crate::CoreError> {
        let state = Arc::new((
            Mutex::new(State {
                value: None,
                stop: false,
            }),
            Condvar::new(),
        ));
        let child = Arc::clone(&state);
        let task_path = path.clone();
        let thread = std::thread::Builder::new()
            .name("typeql-store-idle".into())
            .spawn(move || {
                let (lock, wake) = &*child;
                let mut state = lock.lock().unwrap();
                loop {
                    if state.stop {
                        state.value.take();
                        break;
                    }
                    if state.value.is_none() {
                        state = wake.wait(state).unwrap();
                        continue;
                    }
                    if if state.value.as_ref().is_some_and(|(db, _)| !db.read_only()) {
                        crate::owner_lock::waiting_readers(&task_path)
                    } else {
                        crate::owner_lock::waiting(&task_path)
                    } {
                        state.value.take();
                        continue;
                    }
                    state = wake
                        .wait_timeout(state, Duration::from_millis(20))
                        .unwrap()
                        .0;
                }
            })
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        Ok(Self {
            state,
            thread: Some(thread),
            path,
        })
    }
    pub(super) fn take(&self) -> Option<(Handle, File)> {
        let value = self.state.0.lock().unwrap().value.take();
        if if value.as_ref().is_some_and(|(db, _)| !db.read_only()) {
            crate::owner_lock::waiting_readers(&self.path)
        } else {
            crate::owner_lock::waiting(&self.path)
        } {
            drop(value);
            None
        } else {
            value
        }
    }
    pub(super) fn put(&self, database: Handle, lock: File, retain_writer: bool) {
        if !database.read_only() && !retain_writer {
            drop(database);
            drop(lock);
            return;
        }
        self.state.0.lock().unwrap().value = Some((database, lock));
        self.state.1.notify_one();
    }
}
impl Drop for Idle {
    fn drop(&mut self) {
        self.state.0.lock().unwrap().stop = true;
        self.state.1.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
