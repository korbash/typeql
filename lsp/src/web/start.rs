use super::{freshness, settings::Settings};
use crate::protocol::Explorer;
use serde_json::{json, Value};
#[cfg(unix)]
use std::os::unix::{
    fs::{DirBuilderExt, OpenOptionsExt},
    process::CommandExt,
};
use std::{
    fs,
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
enum Probe {
    Ready,
    Stale(Value),
    Occupied,
    Offline,
}
fn probe(port: u16, identity: &str, revision: &str) -> Probe {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut socket = match TcpStream::connect_timeout(&address, Duration::from_millis(350)) {
        Ok(socket) => socket,
        Err(error) => {
            return if error.kind() == std::io::ErrorKind::ConnectionRefused {
                Probe::Offline
            } else {
                Probe::Occupied
            }
        }
    };
    let _ = socket.set_read_timeout(Some(Duration::from_millis(350)));
    let _ = socket.set_write_timeout(Some(Duration::from_millis(350)));
    if write!(
        socket,
        "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )
    .is_err()
    {
        return Probe::Occupied;
    }
    let mut bytes = Vec::new();
    if socket.take(65536).read_to_end(&mut bytes).is_err() {
        return Probe::Occupied;
    }
    let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Probe::Occupied;
    };
    if !bytes.starts_with(b"HTTP/1.1 200 ") {
        return Probe::Occupied;
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes[end + 4..]) else {
        return Probe::Occupied;
    };
    if value["service"] == "typeql-explorer" && value["workspace"] == identity {
        if value["runtime"] == "rust" && value["revision"] == revision {
            Probe::Ready
        } else {
            Probe::Stale(value)
        }
    } else {
        Probe::Occupied
    }
}
fn request(
    port: u16,
    method: &str,
    path: &str,
    token: &str,
    input: &Value,
) -> Option<(u16, Value)> {
    let mut socket = TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_secs(1),
    )
    .ok()?;
    socket.set_read_timeout(Some(Duration::from_secs(1))).ok()?;
    socket
        .set_write_timeout(Some(Duration::from_secs(1)))
        .ok()?;
    let bytes = if method == "POST" {
        input.to_string()
    } else {
        String::new()
    };
    write!(socket, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Type: application/json\r\nX-TypeQL-Token: {token}\r\nContent-Length: {}\r\n\r\n{bytes}", bytes.len()).ok()?;
    let mut response = Vec::new();
    socket.take(65536).read_to_end(&mut response).ok()?;
    let end = response.windows(4).position(|w| w == b"\r\n\r\n")?;
    let status = std::str::from_utf8(&response[..end])
        .ok()?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()?;
    Some((status, serde_json::from_slice(&response[end + 4..]).ok()?))
}
fn stop_stale(port: u16, settings: &Settings, revision: &str, health: &Value) -> bool {
    let Some((200, session)) = request(port, "GET", "/api/session", "", &Value::Null) else {
        return false;
    };
    let Some(token) = session["token"].as_str() else {
        return false;
    };
    let Some((status, _)) = request(
        port,
        "POST",
        "/api/service/stop",
        token,
        &json!({"workspace":settings.identity(),"revision":health["revision"],"pid":health["pid"]}),
    ) else {
        return false;
    };
    if status == 202 {
        return true;
    }
    if status != 404 || !health["revision"].is_null() {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        let Some(pid) = health["pid"]
            .as_i64()
            .filter(|p| *p > 1 && *p <= i32::MAX as i64)
        else {
            return false;
        };
        let proc = std::path::PathBuf::from(format!("/proc/{pid}"));
        let Ok(exe) = fs::read_link(proc.join("exe")) else {
            return false;
        };
        if exe.file_name().and_then(|s| s.to_str()) != Some("node") {
            return false;
        }
        let Ok(cwd) = fs::read_link(proc.join("cwd")) else {
            return false;
        };
        let Ok(command) = fs::read(proc.join("cmdline")) else {
            return false;
        };
        let script = settings.root.join("web/server/index.ts");
        if !command
            .split(|b| *b == 0)
            .skip(1)
            .filter_map(|b| std::str::from_utf8(b).ok())
            .any(|arg| !arg.is_empty() && super::settings::resolve(&cwd, arg) == script)
        {
            return false;
        }
        if !matches!(probe(port,&settings.identity(),revision), Probe::Stale(current) if current["pid"]==health["pid"])
        {
            return false;
        }
        unsafe { libc::kill(pid as i32, libc::SIGTERM) == 0 }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = revision;
        false
    }
}
pub fn start(root: &Path) -> Result<Explorer, String> {
    let settings = Settings::load(root).map_err(|e| e.message)?;
    let identity = settings.identity();
    let _lock = freshness::StartupLock::acquire(root)?;
    freshness::ensure_frontend(&settings)?;
    let revision = freshness::service_revision(&settings)?;
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder
        .create(settings.root.join(".typeql"))
        .map_err(|e| e.to_string())?;
    for port in settings.port as u32..(settings.port as u32 + 10).min(65536) {
        let port = port as u16;
        match probe(port, &identity, &revision) {
            Probe::Ready => {}
            Probe::Stale(health) => {
                if !stop_stale(port, &settings, &revision, &health) {
                    continue;
                }
                let deadline = Instant::now() + Duration::from_secs(3);
                loop {
                    match probe(port, &identity, &revision) {
                        Probe::Offline => break,
                        Probe::Ready => {
                            return Ok(Explorer {
                                url: format!("http://localhost:{port}"),
                                directory: settings.preview_dir.to_string_lossy().into(),
                            })
                        }
                        Probe::Occupied => break,
                        Probe::Stale(_) => {}
                    }
                    if Instant::now() >= deadline {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                if !matches!(probe(port, &identity, &revision), Probe::Offline) {
                    continue;
                }
            }
            Probe::Occupied => continue,
            Probe::Offline => {}
        }
        if matches!(probe(port, &identity, &revision), Probe::Offline) {
            let mut options = fs::OpenOptions::new();
            options.create(true).append(true);
            #[cfg(unix)]
            options.mode(0o600);
            let log = options
                .open(settings.root.join(".typeql/explorer.log"))
                .map_err(|e| e.to_string())?;
            let mut command = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
            command
                .arg("--web")
                .current_dir(&settings.root)
                .env("TYPEQL_ROOT", &settings.root)
                .env("TYPEQL_PREVIEW_DIR", &settings.preview_dir)
                .env("PORT", port.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::from(log.try_clone().map_err(|e| e.to_string())?))
                .stderr(Stdio::from(log));
            #[cfg(unix)]
            command.process_group(0);
            let mut child = command.spawn().map_err(|e| e.to_string())?;
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut ready = false;
            while Instant::now() < deadline {
                match probe(port, &identity, &revision) {
                    Probe::Ready => {
                        ready = true;
                        break;
                    }
                    Probe::Occupied | Probe::Stale(_) => break,
                    Probe::Offline => {}
                }
                if child.try_wait().map_err(|e| e.to_string())?.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            if !ready {
                let exited = child.try_wait().map_err(|e| e.to_string())?.is_some();
                if exited {
                    continue;
                }
                return Err("Explorer не запустился; см. .typeql/explorer.log".into());
            }
            // Reap this launcher's child without tying its lifetime to stdio LSP.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        return Ok(Explorer {
            url: format!("http://localhost:{port}"),
            directory: settings.preview_dir.to_string_lossy().into(),
        });
    }
    Err("Нет свободного порта для TypeQL Explorer".into())
}
