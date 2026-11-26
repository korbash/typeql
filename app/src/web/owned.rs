//! HTTP lives inside the workspace owner; starting Explorer creates no daemon.
use super::{settings::Settings, ApiError, ApiResult, QueryBackend, Snowflake};
use crate::protocol::Explorer;
use std::{collections::HashMap, sync::Arc};
use tokio_util::sync::CancellationToken;

pub struct Service {
    pub explorer: Explorer,
    revision: String,
    shutdown: CancellationToken,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Service {
    /// `environment` holds the requesting client's Explorer variables; the
    /// owner's own launch environment never configures Explorer.
    pub fn ensure_current(
        &self,
        root: &std::path::Path,
        environment: HashMap<String, String>,
    ) -> Result<(), String> {
        let settings = Settings::with_environment(root, environment).map_err(|e| e.message)?;
        if settings.library.join("web/package.json").is_file() {
            super::freshness::ensure_frontend(&settings)?;
        }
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
    pub fn start(
        root: &std::path::Path,
        environment: HashMap<String, String>,
    ) -> Result<Self, String> {
        let settings = Settings::with_environment(root, environment).map_err(|e| e.message)?;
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
                let backend: Arc<dyn QueryBackend> =
                    Snowflake::new(settings.snowflake.clone(), &settings.execution)?;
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
        let (ready, started) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let result: ApiResult<()> = runtime.block_on(super::serve_owned(
                listener,
                settings,
                backend,
                stop,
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
