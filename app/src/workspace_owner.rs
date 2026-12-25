//! The only process allowed to open the semantic database of a workspace.
//! Clients hold a connection, not a PID lease. EOF releases their engine sessions.
use crate::saved::{FailureReason, RequestFailure};
use crate::{model_builder::ModelBuilder, protocol, workspace::Workspace};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{BufReader, Read, Write},
    net::Shutdown,
    path::Path,
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crate::local_transport::{self, Listener, Stream};
/// Time a stopping owner waits for its running work before it exits anyway.
const STOP_GRACE: Duration = Duration::from_secs(5);
/// Time a client waits for a live owner to open the model before it answers.
const OWNER_READY_LIMIT: Duration = Duration::from_secs(600);
const OWNER_READY_NOTICE: Duration = Duration::from_secs(10);
/// Process variables a launching client passes to the owner it starts.
/// The HTTP client inherits its database settings separately.
pub(crate) const FORWARDED_ENVIRONMENT: &[&str] = &[
    "PATH",
    "HOME",
    "USERPROFILE",
    "LOCALAPPDATA",
    "APPDATA",
    "SystemRoot",
    "WINDIR",
    "COMSPEC",
    "PATHEXT",
    "TEMP",
    "TMP",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "TZ",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "PORT",
    "TYPEQL_LSP_RESTRICT",
    "TYPEQL_LSP_TRUST_PROJECT",
    "TYPEQL_LSP_MEMORY_LIMIT_BYTES",
    "TYPEQL_LUA_INSTRUCTION_BUDGET",
    "TYPEQL_LSP_EVALUATION_TIMEOUT_SECONDS",
    "TYPEQL_STORAGE_TRACE",
    "TYPEQL_WORKER_TIMEOUT_SECONDS",
    "TYPEQL_REBUILD_TIMEOUT_SECONDS",
    "TYPEQL_PREVIEW_DIR",
];

#[test]
fn owner_launch_excludes_consumer_settings() {
    assert!(FORWARDED_ENVIRONMENT
        .iter()
        .all(|name| !name.starts_with("SNOWFLAKE_")
            && !name.starts_with("TYPEQL_SNOWFLAKE_")
            && !name.starts_with("TYPEQL_REFRESH_")));
}

const PROTOCOL: u32 = 7;
fn compatibility(workspace: &Workspace) -> Value {
    json!([
        PROTOCOL,
        typeql_core::ENGINE_HASH,
        env!("TYPEQL_APP_HASH"),
        crate::platform::normalized(&workspace.root),
        crate::platform::normalized(&workspace.library),
        crate::platform::normalized(&workspace.store_path())
    ])
}
fn read(stream: &Stream) -> Result<Value, String> {
    // No buffered read-ahead: connect replies are immediately followed by binary IPC.
    protocol::read_message(&mut BufReader::with_capacity(1, stream))?
        .ok_or_else(|| "Workspace owner disconnected".into())
}
/// Wait for the first byte of the owner's answer while the owner is alive.
/// A starting owner accepts connections before it has opened a large store.
fn await_owner(
    stream: &Stream,
    pid: u32,
    limit: Duration,
    every: Duration,
    mut notice: impl FnMut(Duration),
) -> Result<(), String> {
    stream.set_nonblocking(true).map_err(|e| e.to_string())?;
    let start = Instant::now();
    let mut next = every;
    let result = loop {
        match local_transport::peek(stream, &mut [0]) {
            Ok(0) => {
                break Err(format!(
                    "Workspace owner {pid} exited during startup. Inspect .typeql/workspace-owner.log."
                ))
            }
            Ok(_) => break Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                let waited = start.elapsed();
                if waited >= limit {
                    break Err(format!(
                        "Workspace owner {pid} did not open the model in {} s; inspect .typeql/workspace-owner.log. An existing owner is never stopped automatically.",
                        limit.as_secs()
                    ));
                }
                if waited >= next {
                    notice(waited);
                    next += every;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => {
                break Err(format!("Workspace owner {pid} closed the connection during startup: {error}"))
            }
        }
    };
    stream.set_nonblocking(false).map_err(|e| e.to_string())?;
    result
}
fn write(stream: &Stream, value: &Value) -> Result<(), String> {
    protocol::write_message(&mut &*stream, value)
}
// Publication reports include all names and cells. Stream a single JSON
// document as bounded byte frames, terminated by an empty frame. A dropped
// connection before that terminator is never a successful partial report.
fn publication_reply(method: &str) -> bool {
    matches!(method, "check" | "rebuild" | "report" | "execute_catalog")
}

struct ReportFrames<'a>(&'a Stream);

impl Write for ReportFrames<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let n = bytes.len().min(protocol::MAX_MESSAGE_BYTES);
        if n > 0 {
            protocol::write_body(&mut self.0, &bytes[..n]).map_err(std::io::Error::other)?;
        }
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

fn read_reply(stream: &Stream, method: &str) -> Result<Value, String> {
    if publication_reply(method) {
        let mut reader = BufReader::new(stream);
        let mut report = Vec::new();
        loop {
            let done = protocol::read_frame_with(&mut reader, |bytes| {
                report.extend_from_slice(bytes);
                Ok(bytes.is_empty())
            })?
            .ok_or("Workspace owner disconnected during publication report")?;
            if done {
                return serde_json::from_slice(&report).map_err(|error| error.to_string());
            }
        }
    }
    if method == "execute_saved" {
        return protocol::read_frame_with(
            &mut BufReader::new(stream),
            typeql_protocol::engine::decode,
        )?
        .ok_or_else(|| "Workspace owner disconnected".into());
    }
    read(stream)
}
fn write_reply(stream: &Stream, method: &str, value: &Value) -> Result<(), String> {
    if publication_reply(method) {
        let mut writer = std::io::BufWriter::with_capacity(256 * 1024, ReportFrames(stream));
        serde_json::to_writer(&mut writer, value).map_err(|e| e.to_string())?;
        writer.flush().map_err(|e| e.to_string())?;
        return protocol::write_body(&mut &*stream, &[]);
    }
    let encode = |value: &Value| {
        if method == "execute_saved" {
            // Display types can contain deep products. Use the same binary framing
            // as engine IPC so the local reply doesn't hit the JSON depth limit.
            typeql_protocol::engine::encode(value)
        } else {
            serde_json::to_vec(value).map_err(|error| error.to_string())
        }
    };
    let mut body = encode(value)?;
    if body.len() > protocol::MAX_MESSAGE_BYTES {
        // The size limit applies before any header is written. Closing the
        // connection at this point would disguise a large response as EOF.
        let view = value
            .pointer("/result/value/inspection/scope/path")
            .and_then(Value::as_str);
        let limit = protocol::MAX_MESSAGE_BYTES;
        let mut message = format!("TypeQL workspace reply exceeds {limit} bytes");
        if let Some(path) = view {
            message.push_str(&format!(" for saved view {path}"));
        }
        body = encode(&json!({"error":message,"reason":FailureReason::ResourceLimit}))?;
    }
    protocol::write_body(&mut &*stream, &body)
}

fn result(value: Value) -> Result<Value, String> {
    operation_result(value).map_err(String::from)
}
fn operation_result(mut value: Value) -> Result<Value, RequestFailure> {
    if let Some(error) = value["error"].as_str() {
        let reason =
            serde_json::from_value(value["reason"].clone()).unwrap_or(FailureReason::Internal);
        let data =
            serde_json::from_value(value["data"].clone()).map_err(|error| error.to_string())?;
        Err(RequestFailure {
            reason,
            message: error.to_owned(),
            data,
        })
    } else {
        Ok(value.get_mut("result").map(Value::take).unwrap_or_default())
    }
}
pub(crate) fn private_file(path: &Path) -> Result<File, String> {
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|e| e.to_string())?;
    }
    Ok(file)
}
struct Lifetime {
    hold: Stream,
}
impl Drop for Lifetime {
    fn drop(&mut self) {
        let _ = self.hold.shutdown(Shutdown::Both);
    }
}
#[derive(Clone)]
pub struct Client {
    address: String,
    token: String,
    pid: u32,
    compatibility: Value,
    owner: String,
    _lifetime: Arc<Lifetime>,
}
impl Client {
    pub(crate) fn pid(&self) -> u32 { self.pid }
    pub fn connect(workspace: &Workspace) -> Result<Self, String> {
        let directory = workspace.root.join(".typeql");
        local_transport::private_directory(&directory)?;
        let startup = private_file(&directory.join("workspace-owner-start.lock"))?;
        startup.lock().map_err(|e| e.to_string())?;
        let metadata = directory.join("workspace-owner.json");
        let mut launched = false;
        let (notify_exit, exited) = std::sync::mpsc::channel();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Ok(bytes) = fs::read(&metadata) {
                if let Ok(info) = serde_json::from_slice::<Value>(&bytes) {
                    if let (Some(address), Some(token)) =
                        (info["address"].as_str(), info["token"].as_str())
                    {
                        let pid = info["pid"].as_u64().ok_or("Missing owner PID")? as u32;
                        let lock = private_file(&directory.join("workspace-owner.lock"))?;
                        if lock.try_lock().is_err() && is_local_address(address) {
                            if let Ok(stream) = Stream::connect(address) {
                                if let Err(error) = local_transport::verify(&stream, pid) {
                                    // A child we just launched can bind the old
                                    // socket path before replacing discovery.
                                    // Never send the capability using that stale PID.
                                    if launched && Instant::now() < deadline {
                                        std::thread::sleep(Duration::from_millis(10));
                                        continue;
                                    }
                                    return Err(error);
                                }
                                write(
                                    &stream,
                                    &json!({"token":token,"compatibility":compatibility(workspace),"method":"hold"}),
                                )?;
                                // The owner answers once it has opened the store.
                                await_owner(
                                    &stream,
                                    pid,
                                    OWNER_READY_LIMIT,
                                    OWNER_READY_NOTICE,
                                    |waited| {
                                        eprintln!(
                                            "typeql: waiting for workspace owner {pid} to open the model ({} s)",
                                            waited.as_secs()
                                        )
                                    },
                                )?;
                                stream
                                    .set_read_timeout(Some(Duration::from_secs(30)))
                                    .map_err(|e| e.to_string())?;
                                let owner = result(read(&stream)?)?
                                    .as_str()
                                    .ok_or("Invalid owner identity")?
                                    .to_owned();
                                stream.set_nonblocking(true).map_err(|e| e.to_string())?;
                                return Ok(Self {
                                    address: address.into(),
                                    token: token.into(),
                                    pid,
                                    compatibility: compatibility(workspace),
                                    owner,
                                    _lifetime: Arc::new(Lifetime { hold: stream }),
                                });
                            }
                        }
                    }
                }
            }
            if !launched {
                let lock = private_file(&directory.join("workspace-owner.lock"))?;
                if lock.try_lock().is_ok() {
                    // Fail before spawning or waiting when the owner cannot
                    // publish an address. Existing owners use discovery above.
                    #[cfg(unix)]
                    socket_address(&directory)?;
                    drop(lock);
                    let log = fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(directory.join("workspace-owner.log"))
                        .map_err(|e| e.to_string())?;
                    let mut command = Command::new(crate::platform::worker_binary()?);
                    command.env_clear();
                    for &name in FORWARDED_ENVIRONMENT {
                        if let Some(value) = std::env::var_os(name) {
                            command.env(name, value);
                        }
                    }
                    workspace.configure(&mut command);
                    command
                        .arg("--workspace-owner")
                        .env("TYPEQL_SELECTED_LAUNCHER", "owner")
                        .env("TYPEQL_STORE_FILE", workspace.store_path())
                        .stdin(Stdio::null())
                        .stdout(Stdio::from(log.try_clone().map_err(|e| e.to_string())?))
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
                        // The shared owner must outlive its launcher's console.
                        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
                    }
                    let mut child = command.spawn().map_err(|e| e.to_string())?;
                    let notify_exit = notify_exit.clone();
                    std::thread::spawn(move || {
                        let _ = notify_exit.send(child.wait());
                    });
                    launched = true;
                }
            }
            if let Ok(status) = exited.try_recv() {
                let status = status.map_err(|e| format!("Cannot wait for workspace owner: {e}"))?;
                return Err(format!("Workspace owner exited during startup ({status}). Inspect .typeql/workspace-owner.log."));
            }
            if Instant::now() >= deadline {
                return Err("Workspace owner did not start; inspect .typeql/workspace-owner.log. An existing owner is never stopped automatically.".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    pub fn open(&self, method: &str, params: Value) -> Result<Stream, String> {
        let stream = Stream::connect(&self.address).map_err(|e| e.to_string())?;
        local_transport::verify(&stream, self.pid)?;
        stream
            .set_read_timeout(match method {
                "check" | "rebuild" | "rebuild_errors" | "wait" | "execute_saved"
                | "execute_catalog" => None,
                _ => Some(Duration::from_secs(30)),
            })
            .map_err(|e| e.to_string())?;
        stream
            .set_write_timeout(Some(Duration::from_secs(1)))
            .map_err(|e| e.to_string())?;
        write(
            &stream,
            &json!({"token":self.token,"compatibility":self.compatibility,"owner":self.owner,"method":method,"params":params}),
        )?;
        Ok(stream)
    }
    pub fn is_alive(&self) -> bool {
        match local_transport::peek(&self._lifetime.hold, &mut [0]) {
            Ok(0) => false,
            Ok(_) => true,
            Err(error) => error.kind() == std::io::ErrorKind::WouldBlock,
        }
    }
    pub fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        result(read_reply(&self.open(method, params)?, method)?)
    }
    pub(crate) fn call_until(
        &self,
        method: &str,
        params: Value,
        cancel: impl Fn() -> bool,
    ) -> Result<Value, RequestFailure> {
        let stream = self.open(method, params)?;
        stream.set_nonblocking(true).map_err(|e| e.to_string())?;
        loop {
            if cancel() {
                return Err(RequestFailure::cancelled());
            }
            match local_transport::peek(&stream, &mut [0]) {
                Ok(0) => return Err("Workspace owner disconnected".into()),
                Ok(_) => {
                    stream.set_nonblocking(false).map_err(|e| e.to_string())?;
                    return operation_result(read_reply(&stream, method)?);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                Err(error) => return Err(error.to_string().into()),
            }
        }
    }
    pub fn wait(&self, cancel: impl Fn() -> bool) -> Result<(), RequestFailure> {
        self.call_until("wait", Value::Null, cancel).map(|_| ())
    }
    pub fn endpoint(&self) -> Result<crate::engine_host::Endpoint, String> {
        self.endpoint_cancellable(|| false).map_err(String::from)
    }
    pub(crate) fn endpoint_cancellable(
        &self,
        cancel: impl Fn() -> bool,
    ) -> Result<crate::engine_host::Endpoint, RequestFailure> {
        let stream = self.open("connect", Value::Null)?;
        stream.set_nonblocking(true).map_err(|e| e.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if cancel() {
                return Err(RequestFailure::cancelled());
            }
            if Instant::now() >= deadline {
                return Err("Engine connection timed out".into());
            }
            match local_transport::peek(&stream, &mut [0]) {
                Ok(0) => return Err("Workspace owner disconnected".into()),
                Ok(_) => break,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                Err(e) => return Err(e.to_string().into()),
            }
        }
        stream.set_nonblocking(false).map_err(|e| e.to_string())?;
        let info = result(read(&stream)?)?;
        let session = info["session"].as_u64().ok_or("Invalid engine session")?;
        // The stream now carries engine frames for a worker's entire lifetime.
        // Its unit deadlines/cancellation are enforced by the worker supervisor;
        // inheriting the RPC deadline aborts long storage publications.
        stream.set_read_timeout(None).map_err(|e| e.to_string())?;
        stream.set_write_timeout(None).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            Ok(crate::engine_host::Endpoint { session, stream })
        }
        #[cfg(windows)]
        {
            Ok(crate::engine_host::Endpoint {
                session,
                pipe: info["pipe"].as_str().ok_or("Invalid engine pipe")?.into(),
            })
        }
    }
}
#[cfg(unix)]
fn relay(mut tcp: Stream, mut unix: std::os::unix::net::UnixStream) {
    let (mut tcp_read, mut unix_write) = match tcp
        .try_clone()
        .and_then(|peer| Ok((peer, unix.try_clone()?)))
    {
        Ok(pair) => pair,
        Err(error) => {
            eprintln!("typeql: cannot relay owner engine connection: {error}");
            return;
        }
    };
    let other = match std::thread::Builder::new()
        .name("typeql-owner-relay".into())
        .spawn(move || {
            let _ = std::io::copy(&mut tcp_read, &mut unix_write);
            let _ = unix_write.shutdown(Shutdown::Write);
        }) {
        Ok(thread) => thread,
        Err(error) => {
            eprintln!("typeql: cannot start owner engine relay: {error}");
            return;
        }
    };
    let _ = std::io::copy(&mut unix, &mut tcp);
    let _ = tcp.shutdown(Shutdown::Both);
    let _ = unix.shutdown(Shutdown::Both);
    let _ = other.join();
}
#[derive(Default)]
struct Context {
    sessions: HashSet<u64>,
}
type Owners = Arc<Mutex<HashMap<String, Context>>>;
#[derive(Default)]
struct Service {
    stop: std::sync::atomic::AtomicBool,
    connections: Mutex<HashMap<u64, Stream>>,
    #[cfg(test)]
    panic_in_request: std::sync::atomic::AtomicBool,
}
struct Connection {
    id: u64,
    service: Arc<Service>,
}
impl Drop for Connection {
    fn drop(&mut self) {
        self.service.connections.lock().unwrap().remove(&self.id);
    }
}
struct ContextGuard {
    owner: String,
    owners: Owners,
    host: crate::engine_host::Host,
}
impl Drop for ContextGuard {
    fn drop(&mut self) {
        let context = self.owners.lock().unwrap().remove(&self.owner);
        if let Some(context) = context {
            for session in context.sessions {
                let _ = self.host.disconnect(session);
            }
        }
    }
}
pub fn run(workspace: Workspace) -> Result<i32, String> {
    let mut journal = crate::journal::Lifetime::start(&workspace.root, "owner");
    journal.reason("owner startup/transport failure or unwind");
    let directory = workspace.root.join(".typeql");
    local_transport::private_directory(&directory)?;
    let _lock = private_file(&directory.join("workspace-owner.lock"))?;
    _lock
        .try_lock()
        .map_err(|_| "A workspace owner is already running".to_owned())?;
    let address = socket_address(&directory)?;
    #[cfg(unix)]
    let _ = fs::remove_file(&address);
    let listener = Listener::bind(&address).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&address, fs::Permissions::from_mode(0o600))
            .map_err(|e| e.to_string())?;
    }
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let metadata = directory.join("workspace-owner.json");
    let mut file = private_file(&metadata)?;
    file.set_len(0).map_err(|e| e.to_string())?;
    file.write_all(
        json!({"address":address,"token":token,"pid":std::process::id()})
            .to_string()
            .as_bytes(),
    )
    .map_err(|e| e.to_string())?;
    let model = ModelBuilder::owned(workspace.clone())?;
    model.register_owner();
    let service = Arc::new(Service::default());
    let owners: Owners = Default::default();
    let mut tasks = Vec::new();
    while !service.stop.load(std::sync::atomic::Ordering::Acquire) {
        tasks.retain(|task: &std::thread::JoinHandle<()>| !task.is_finished());
        match listener.accept() {
            Ok((stream, _)) => {
                let (token, workspace, model, owners) = (
                    token.clone(),
                    workspace.clone(),
                    model.clone(),
                    owners.clone(),
                );
                static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let tracked = match stream.try_clone() {
                    Ok(stream) => stream,
                    Err(error) => {
                        eprintln!("typeql: cannot track owner connection: {error}");
                        continue;
                    }
                };
                service.connections.lock().unwrap().insert(id, tracked);
                let connection = Connection {
                    id,
                    service: service.clone(),
                };
                match std::thread::Builder::new()
                    .name("typeql-owner-connection".into())
                    .spawn(move || {
                        let _connection = connection;
                        if let Err(error) = handle(
                            stream,
                            &token,
                            &workspace,
                            model,
                            owners,
                            _connection.service.clone(),
                        ) {
                            eprintln!("typeql: owner connection failed: {error}");
                        }
                    }) {
                    Ok(task) => tasks.push(task),
                    Err(error) => eprintln!("typeql: cannot start owner connection: {error}"),
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if let Err(error) =
                    local_transport::wait_for_connection(&listener, Duration::from_millis(10))
                {
                    eprintln!("typeql: cannot wait for owner connections: {error}");
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            Err(error) => {
                eprintln!("typeql: cannot accept owner connection: {error}");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
    if service.stop.load(std::sync::atomic::Ordering::Acquire) {
        journal.reason("explicit stop request");
        // Stopping always works: running work is interrupted below; if it does
        // not end in time, the process leaves without it.
        let (metadata, address) = (metadata.clone(), address.clone());
        std::thread::spawn(move || {
            std::thread::sleep(STOP_GRACE);
            eprintln!("typeql: owner work did not stop in {STOP_GRACE:?}; exiting");
            let _ = fs::remove_file(metadata);
            #[cfg(unix)]
            let _ = fs::remove_file(address);
            std::process::exit(0);
        });
    }
    for stream in service.connections.lock().unwrap().values() {
        let _ = stream.shutdown(Shutdown::Both);
    }
    model.shutdown();
    for task in tasks {
        let _ = task.join();
    }
    let _ = fs::remove_file(metadata);
    #[cfg(unix)]
    let _ = fs::remove_file(address);
    Ok(0)
}
fn handle(
    stream: Stream,
    token: &str,
    workspace: &Workspace,
    model: Arc<ModelBuilder>,
    owners: Owners,
    service: Arc<Service>,
) -> Result<(), String> {
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(|e| e.to_string())?;
    let request = read(&stream)?;
    if request["token"] != token {
        return Err("Invalid owner capability".into());
    }
    if request["method"] == "stop" {
        if request["root"] != crate::platform::normalized(&workspace.root) {
            return Err("Foreign workspace stop request".into());
        }
        write(&stream, &json!({"result":true}))?;
        service
            .stop
            .store(true, std::sync::atomic::Ordering::Release);
        return Ok(());
    }
    stream.set_read_timeout(None).map_err(|e| e.to_string())?;
    let method = request["method"].as_str().unwrap_or("");
    if request["compatibility"] != compatibility(workspace) {
        return write_reply(
            &stream,
            method,
            &json!({"error":"Incompatible workspace owner protocol, engine or SDK. Close clients and stop the owner explicitly before upgrading."}),
        );
    }
    if method == "hold" {
        let owner = uuid::Uuid::new_v4().to_string();
        owners
            .lock()
            .unwrap()
            .insert(owner.clone(), Context::default());
        let _guard = ContextGuard {
            owner: owner.clone(),
            owners: owners.clone(),
            host: model.host.clone(),
        };
        write(&stream, &json!({"result":owner}))?;
        let _ = (&stream).read(&mut [0]);
        return Ok(());
    }
    let owner = request["owner"].as_str().ok_or("Missing client context")?;
    if !owners.lock().unwrap().contains_key(owner) {
        return write_reply(&stream, method, &json!({"error":"Client context closed"}));
    }
    let params = &request["params"];
    let session = params["session"].as_u64().unwrap_or(0);
    if matches!(method, "disconnect" | "script")
        && !owners
            .lock()
            .unwrap()
            .get(owner)
            .is_some_and(|context| context.sessions.contains(&session))
    {
        return write(
            &stream,
            &json!({"error":"Engine session belongs to another client"}),
        );
    }
    let answer =
        crate::saved::catch_request_panic("Owner request", || -> Result<Value, RequestFailure> {
            match method {
                "execute_saved" | "execute_catalog" => {
                    let request: crate::saved::SavedRequest =
                        serde_json::from_value(params.clone())
                            .map_err(|error| error.to_string())?;
                    if method != request.workspace_method() {
                        return Err(RequestFailure::invalid("Incorrect saved request framing"));
                    }
                    let peer = PeerWatch::start(&stream, &model)?;
                    Ok(crate::saved::wire(
                        model.execute_saved(request, || peer.gone())?,
                    )?)
                }
                "report" => Ok(model.report()?),
                "rebuild" => {
                    let peer = PeerWatch::start(&stream, &model)?;
                    model.rebuild(|| peer.gone())
                }
                "check" => {
                    let peer = PeerWatch::start(&stream, &model)?;
                    model.check(|| peer.gone())
                }
                "rebuild_errors" => {
                    let peer = PeerWatch::start(&stream, &model)?;
                    model.rebuild_errors(|| peer.gone())
                }
                "connect" => {
                    #[cfg(unix)]
                    let relay_stream = stream.try_clone().map_err(|e| e.to_string())?;
                    let endpoint = model.host.connect()?;
                    let session = endpoint.session;
                    owners
                        .lock()
                        .unwrap()
                        .get_mut(owner)
                        .ok_or("Client context closed")?
                        .sessions
                        .insert(session);
                    #[cfg(unix)]
                    {
                        write(&stream, &json!({"result":{"session":session}}))?;
                        relay(relay_stream, endpoint.stream);
                    }
                    #[cfg(windows)]
                    {
                        write(
                            &stream,
                            &json!({"result":{"session":session,"pipe":endpoint.pipe}}),
                        )?;
                    }
                    return Ok(Value::Null);
                }
                "disconnect" => {
                    model.host.disconnect(session)?;
                    if let Some(context) = owners.lock().unwrap().get_mut(owner) {
                        context.sessions.remove(&session);
                    }
                    Ok(Value::Null)
                }
                "wait" => {
                    let peer = PeerWatch::start(&stream, &model)?;
                    model.wait(|| {
                        #[cfg(test)]
                        if service
                            .panic_in_request
                            .swap(false, std::sync::atomic::Ordering::AcqRel)
                        {
                            panic!("injected owner request panic");
                        }
                        peer.gone()
                    })?;
                    Ok(Value::Null)
                }
                "saved" => {
                    let paths: Vec<std::path::PathBuf> =
                        serde_json::from_value(params["paths"].clone())
                            .map_err(|_| RequestFailure::invalid("Missing saved file paths"))?;
                    if paths.iter().any(|path| !path.starts_with(&workspace.root)) {
                        return Err(RequestFailure::invalid("Saved file is outside workspace"));
                    }
                    if params["discover"] == true {
                        model.did_change_files(paths)?;
                    } else {
                        model.record_saved(paths)?;
                    }
                    Ok(Value::Null)
                }
                "stats" => Ok(model.host.stats()?),

                "script" => Ok(json!(model.host.bind_script_context(session)?)),
                "inputs" => Ok(json!(model.input_version()?)),
                _ => Err(format!("Unknown workspace owner operation: {method}").into()),
            }
        })
        .and_then(|answer| answer);
    if method == "connect" && answer.is_ok() {
        return Ok(());
    }
    write_reply(
        &stream,
        method,
        &match answer {
            Ok(value) => Value::Object([("result".into(), value)].into_iter().collect()),
            Err(error) => json!({"error":error.message,"reason":error.reason,"data":error.data}),
        },
    )
}

fn socket_address(directory: &Path) -> Result<String, String> {
    #[cfg(unix)]
    {
        local_transport::socket_path(directory, "workspace-owner.sock")
    }
    #[cfg(windows)]
    {
        Ok(format!(
            r"\\.\pipe\typeql-owner-{}",
            local_transport::endpoint_hash(directory.to_string_lossy().as_bytes())
        ))
    }
}
fn is_local_address(address: &str) -> bool {
    #[cfg(unix)]
    {
        address.starts_with('/')
    }
    #[cfg(windows)]
    {
        address.starts_with(r"\\.\pipe\typeql-")
    }
}

/// Explicit recovery works across SDK hash changes; it never starts an owner.
pub fn stop(workspace: &Workspace) -> Result<(), String> {
    let directory = workspace.root.join(".typeql");
    local_transport::private_directory(&directory)?;
    let startup = private_file(&directory.join("workspace-owner-start.lock"))?;
    startup.lock().map_err(|e| e.to_string())?;
    let lock = private_file(&directory.join("workspace-owner.lock"))?;
    if lock.try_lock().is_ok() {
        return Ok(());
    }
    let info: Value = serde_json::from_slice(
        &fs::read(directory.join("workspace-owner.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let address = info["address"]
        .as_str()
        .filter(|s| is_local_address(s))
        .ok_or("Workspace owner has an invalid local endpoint")?;
    let stream = Stream::connect(address).map_err(|e| e.to_string())?;
    local_transport::verify(
        &stream,
        info["pid"].as_u64().ok_or("Missing owner PID")? as u32,
    )?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    write(
        &stream,
        &json!({"token":info["token"],"method":"stop","root":crate::platform::normalized(&workspace.root)}),
    )?;
    // An owner that already stops no longer answers; it releases its lock
    // within its grace period.
    if let Ok(reply) = read(&stream) {
        result(reply)?;
    }
    let deadline = Instant::now() + Duration::from_secs(15);
    while lock.try_lock().is_err() {
        if Instant::now() >= deadline {
            return Err("Owner is still shutting down".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests;

/// Cancels a model wait when its client disconnects: a watcher thread observes
/// the connection and interrupts the builder's condition variable.
struct PeerWatch {
    gone: Arc<std::sync::atomic::AtomicBool>,
    done: Arc<std::sync::atomic::AtomicBool>,
}
impl PeerWatch {
    fn start(stream: &local_transport::Stream, model: &Arc<ModelBuilder>) -> Result<Self, String> {
        use std::sync::atomic::{AtomicBool, Ordering};
        let peer = stream.try_clone().map_err(|e| e.to_string())?;
        let (gone, done) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let (flag, finished, model) = (gone.clone(), done.clone(), Arc::downgrade(model));
        std::thread::spawn(move || loop {
            // Unix sockets block until the client closes or writes; a named
            // pipe peek never blocks, so it is re-checked at a coarse interval.
            match local_transport::peek(&peer, &mut [0]) {
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if finished.load(Ordering::Acquire) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Ok(n) if n > 0 => return,
                _ => {
                    flag.store(true, Ordering::Release);
                    if let Some(model) = model.upgrade() {
                        model.interrupt();
                    }
                    return;
                }
            }
        });
        Ok(Self { gone, done })
    }
    fn gone(&self) -> bool {
        self.gone.load(std::sync::atomic::Ordering::Acquire)
    }
}
impl Drop for PeerWatch {
    fn drop(&mut self) {
        self.done.store(true, std::sync::atomic::Ordering::Release);
    }
}

