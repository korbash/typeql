//! Explorer runs as a consumer of the same workspace owner as LSP. Only
//! the client process reads the connection settings or touches the DB.
use super::{freshness, owned::Service, settings::Settings};
use crate::{
    protocol::Explorer,
    workspace::Workspace,
    workspace_owner::{private_file, Client, FORWARDED_ENVIRONMENT},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Serialize, Deserialize)]
struct Discovery {
    owner: u32,
    revision: String,
    explorer: Explorer,
}

fn io(error: std::io::Error) -> String {
    error.to_string()
}
const POLL: Duration = Duration::from_millis(25);

// A stop followed by a fast restart may replace the token at the same port.
// A crashed client can also leave a stale discovery file without a lock.
pub(crate) fn still_running(root: &Path, cached: &Explorer) -> bool {
    let dir = root.join(".typeql");
    let Ok(lock) = fs::File::open(dir.join("explorer.lock")) else {
        return false;
    };
    matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock))
        && fs::read(dir.join("explorer.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Discovery>(&bytes).ok())
            .is_some_and(|record| {
                record.explorer.url == cached.url
                    && record.explorer.access_token == cached.access_token
            })
}

pub fn start(root: &Path) -> Result<Explorer, String> {
    let settings = Settings::load(root).map_err(|e| e.message)?;
    freshness::ensure_frontend(&settings)?;
    let workspace = Workspace::load(&settings.root)?;
    let client = Client::connect(&workspace)?;
    let dir = workspace.root.join(".typeql");
    let startup = private_file(&dir.join("explorer-start.lock"))?;
    startup.lock().map_err(io)?;
    let active = private_file(&dir.join("explorer.lock"))?;
    let info = dir.join("explorer.json");
    let revision = freshness::service_revision(&settings)?;
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut launched = false;
    let (send, exited) = std::sync::mpsc::channel();
    loop {
        match active.try_lock() {
            Ok(()) => {
                if !launched {
                    if info.exists() {
                        fs::remove_file(&info).map_err(io)?;
                    }
                    let mut command = Command::new(crate::platform::worker_binary()?);
                    command.env_clear();
                    for name in FORWARDED_ENVIRONMENT
                        .iter()
                        .copied()
                        .chain(super::settings::ENVIRONMENT_VARIABLES)
                    {
                        if let Some(value) = std::env::var_os(name) {
                            command.env(name, value);
                        }
                    }
                    workspace.configure(&mut command);
                    let log = private_file(&dir.join("explorer.log"))?;
                    log.set_len(0).map_err(io)?;
                    command
                        .arg("--explorer-client")
                        .env("TYPEQL_SELECTED_LAUNCHER", "explorer")
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(log);
                    #[cfg(unix)]
                    {
                        use std::os::unix::process::CommandExt;
                        command.process_group(0);
                    }
                    #[cfg(windows)]
                    {
                        use std::os::windows::process::CommandExt;
                        use windows_sys::Win32::System::Threading::{
                            CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS,
                        };
                        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
                    }
                    let mut child = command.spawn().map_err(io)?;
                    let send = send.clone();
                    thread::spawn(move || {
                        let _ = send.send(child.wait());
                    });
                    launched = true;
                }
                active.unlock().map_err(io)?;
            }
            Err(fs::TryLockError::WouldBlock) => {
                if let Some(record) = fs::read(&info)
                    .ok()
                    .and_then(|b| serde_json::from_slice::<Discovery>(&b).ok())
                {
                    if record.owner == client.pid() {
                        if record.revision != revision {
                            return Err("В workspace запущен несовместимый Explorer. Выполните typeql --web-stop перед обновлением конфигурации.".into());
                        }
                        if !super::matches(r"^http://localhost:[0-9]{1,5}$", &record.explorer.url)
                            || !record
                                .explorer
                                .access_token
                                .as_deref()
                                .is_some_and(|s| super::matches("^[0-9a-f]{64}$", s))
                        {
                            return Err("Invalid local Explorer address".into());
                        }
                        return Ok(record.explorer);
                    }
                }
            }
            Err(fs::TryLockError::Error(error)) => return Err(io(error)),
        }
        if exited.try_recv().is_ok() || Instant::now() >= deadline {
            return Err("Explorer did not start. Inspect .typeql/explorer.log.".into());
        }
        thread::sleep(POLL);
    }
}

pub fn run_client(workspace: Workspace) -> Result<i32, String> {
    let dir = workspace.root.join(".typeql");
    crate::local_transport::private_directory(&dir)?;
    let active = private_file(&dir.join("explorer.lock"))?;
    active.lock().map_err(io)?;
    let info = dir.join("explorer.json");
    let client = Client::connect(&workspace)?;
    let settings = Settings::load(&workspace.root).map_err(|e| e.message)?;
    let revision = freshness::service_revision(&settings)?;
    let service = Service::start(settings)?;
    let payload = serde_json::to_vec(&Discovery {
        owner: client.pid(),
        revision,
        explorer: service.explorer.clone(),
    })
    .map_err(|e| e.to_string())?;
    let temp = dir.join(format!("explorer-{}.tmp", uuid::Uuid::new_v4()));
    private_file(&temp)?.write_all(&payload).map_err(io)?;
    fs::rename(&temp, &info).map_err(io)?;
    while client.is_alive() && !service.is_finished() && info.is_file() {
        thread::sleep(Duration::from_millis(100));
    }
    let _ = fs::remove_file(info);
    drop(service);
    Ok(0)
}

pub fn stop(root: &Path) -> Result<i32, String> {
    let dir = root.join(".typeql");
    if !dir.is_dir() {
        return Ok(0);
    }
    crate::local_transport::private_directory(&dir)?;
    let startup = private_file(&dir.join("explorer-start.lock"))?;
    startup.lock().map_err(io)?;
    let info = dir.join("explorer.json");
    if info.exists() {
        fs::remove_file(info).map_err(io)?;
    }
    wait_for_stop(root)?;
    Ok(0)
}

pub fn wait_for_stop(root: &Path) -> Result<(), String> {
    let path = root.join(".typeql/explorer.lock");
    if !path.exists() {
        return Ok(());
    }
    let active = private_file(&path)?;
    let deadline = Instant::now() + Duration::from_secs(8);
    while active.try_lock().is_err() {
        if Instant::now() >= deadline {
            return Err("Explorer is still shutting down".into());
        }
        thread::sleep(POLL);
    }
    Ok(())
}
