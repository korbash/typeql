//! HTTP lives inside the workspace owner; starting Explorer creates no daemon.
use super::{settings::Settings, ApiError, ApiResult, QueryBackend, Snowflake};
use crate::protocol::Explorer;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};
use std::time::Instant;
use tokio_util::sync::CancellationToken;

pub struct Activity {
    last: Mutex<Instant>,
    busy: AtomicUsize,
}
impl Default for Activity {
    fn default() -> Self {
        Self {
            last: Mutex::new(Instant::now()),
            busy: AtomicUsize::new(0),
        }
    }
}
pub struct Request(Arc<Activity>);
impl Activity {
    pub fn enter(self: &Arc<Self>) -> Request {
        self.busy.fetch_add(1, Ordering::AcqRel);
        *self.last.lock().unwrap() = Instant::now();
        Request(self.clone())
    }
    pub fn last_used(&self) -> Instant {
        if self.busy.load(Ordering::Acquire) > 0 {
            Instant::now()
        } else {
            *self.last.lock().unwrap()
        }
    }
}
impl Drop for Request {
    fn drop(&mut self) {
        *self.0.last.lock().unwrap() = Instant::now();
        self.0.busy.fetch_sub(1, Ordering::AcqRel);
    }
}
pub struct Service {
    pub explorer: Explorer,
    pub activity: Arc<Activity>,
    revision: String,
    shutdown: CancellationToken,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Service {
    pub fn ensure_current(&self, root: &std::path::Path) -> Result<(), String> {
        let settings = Settings::load(root).map_err(|e| e.message)?;
        super::freshness::ensure_frontend(&settings)?;
        if super::freshness::service_revision(&settings)? != self.revision {
            return Err("В workspace запущен несовместимый Explorer. Выполните typeql owner stop перед обновлением конфигурации или SDK.".into());
        }
        Ok(())
    }
    pub fn is_finished(&self) -> bool {
        self.thread
            .as_ref()
            .is_none_or(|thread| thread.is_finished())
    }
    pub fn start(root: &std::path::Path) -> Result<Self, String> {
        let settings = Settings::load(root).map_err(|e| e.message)?;
        super::freshness::ensure_frontend(&settings)?;
        let revision = super::freshness::service_revision(&settings)?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let (listener, backend, port) = runtime
            .block_on(async {
                let mut listener = None;
                for port in settings.port as u32..(settings.port as u32 + 10).min(65536) {
                    match tokio::net::TcpListener::bind(("127.0.0.1", port as u16)).await {
                        Ok(socket) => {
                            listener = Some(socket);
                            break;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => continue,
                        Err(e) => return Err(ApiError::internal(e)),
                    }
                }
                let listener =
                    listener.ok_or_else(|| ApiError::new(500, "No free Explorer port"))?;
                let port = listener.local_addr().map_err(ApiError::internal)?.port();
                let backend: Arc<dyn QueryBackend> = Snowflake::new(settings.snowflake.clone())?;
                Ok::<_, ApiError>((listener, backend, port))
            })
            .map_err(|e| e.message)?;
        let mut random = [0u8; 32];
        openssl::rand::rand_bytes(&mut random).map_err(|e| e.to_string())?;
        let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let explorer = Explorer {
            access_token: Some(token.clone()),
            url: format!("http://localhost:{port}"),
            directory: settings.preview_dir.to_string_lossy().into_owned(),
        };
        let shutdown = CancellationToken::new();
        let stop = shutdown.clone();
        let activity = Arc::new(Activity::default());
        let requests = activity.clone();
        let (ready, started) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let result: ApiResult<()> = runtime.block_on(super::serve_owned(
                listener,
                settings,
                backend,
                stop,
                Some(requests),
                Some(ready),
                token,
            ));
            if let Err(error) = result {
                eprintln!("typeql-owner: Explorer stopped: {error}");
            }
        });
        match started.recv().map_err(|e| e.to_string())? {
            Ok(()) => {}
            Err(error) => {
                let _ = thread.join();
                return Err(error);
            }
        }
        Ok(Self {
            explorer,
            activity,
            revision,
            shutdown,
            thread: Some(thread),
        })
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        self.shutdown.cancel();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
