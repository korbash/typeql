//! Cooperative disk-store ownership, shared by native owners and SDK adapters.
//! Waiters request an idle owner to yield; the OS lock remains authoritative.
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
#[derive(Debug)]
pub enum LockError {
    Busy,
    Io(String),
}
impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy => f.write_str("semantic database is busy"),
            Self::Io(e) => f.write_str(e),
        }
    }
}
impl From<String> for LockError {
    fn from(e: String) -> Self {
        Self::Io(e)
    }
}
thread_local! { static DEADLINE: std::cell::Cell<Option<std::time::Instant>> = const {std::cell::Cell::new(None)}; }
/// Bound cooperative lock waits on actor threads. Ordinary CLI owners still wait.
pub fn bounded<T>(duration: std::time::Duration, f: impl FnOnce() -> T) -> T {
    struct Reset(Option<std::time::Instant>);
    impl Drop for Reset {
        fn drop(&mut self) {
            DEADLINE.with(|v| v.set(self.0));
        }
    }
    let _reset = Reset(DEADLINE.with(|v| v.replace(Some(std::time::Instant::now() + duration))));
    f()
}
fn pause() -> Result<(), LockError> {
    if DEADLINE.with(|v| {
        v.get()
            .is_some_and(|deadline| std::time::Instant::now() >= deadline)
    }) {
        return Err(LockError::Busy);
    }
    std::thread::sleep(std::time::Duration::from_millis(1));
    Ok(())
}
static NEXT: AtomicU64 = AtomicU64::new(0);
fn directory(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".waiters");
    name.into()
}
#[allow(dead_code)] // The application only acquires locks; native owners also yield.
pub fn waiting(path: &Path) -> bool {
    waiting_mode(path, false)
}
pub fn waiting_readers(path: &Path) -> bool {
    waiting_mode(path, true)
}
fn waiting_mode(path: &Path, readers: bool) -> bool {
    match fs::read_dir(directory(path)) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .filter(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                name.starts_with("w-") || name.starts_with("r-")
            })
            .any(|entry| {
                let Ok(file) = fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(entry.path())
                else {
                    return false;
                };
                if file.try_lock().is_ok() {
                    let _ = fs::remove_file(entry.path());
                    false
                } else {
                    readers || entry.file_name().to_string_lossy().starts_with("w-")
                }
            }),
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}
pub fn acquire(path: &Path) -> Result<fs::File, LockError> {
    acquire_mode(path, false)
}
#[allow(dead_code)]
pub fn acquire_read(path: &Path) -> Result<fs::File, LockError> {
    acquire_mode(path, true)
}
fn acquire_mode(path: &Path, read: bool) -> Result<fs::File, LockError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let directory = directory(path);
    fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    if read {
        while waiting(path) {
            pause()?;
        }
    }
    let request = directory.join(format!(
        "{}-{}-{stamp}-{}",
        if read { "r" } else { "w" },
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    struct Waiter {
        path: PathBuf,
        _file: Option<fs::File>,
    }
    impl Drop for Waiter {
        fn drop(&mut self) {
            self._file.take();
            let _ = fs::remove_file(&self.path);
        }
    }
    let pending = directory.join(format!(
        ".pending-{}-{stamp}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let intent = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&pending)
        .map_err(|e| e.to_string())?;
    intent.lock().map_err(|e| e.to_string())?;
    let mut waiter = Waiter {
        path: pending,
        _file: Some(intent),
    };
    fs::rename(&waiter.path, &request).map_err(|e| e.to_string())?;
    waiter.path = request;
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(PathBuf::from(name))
        .map_err(|e| e.to_string())?;
    loop {
        let result = if read {
            file.try_lock_shared()
        } else {
            file.try_lock()
        };
        match result {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) => pause()?,
            Err(std::fs::TryLockError::Error(error)) => {
                return Err(LockError::Io(format!("semantic database lock: {error}")))
            }
        }
    }
    Ok(file)
}
