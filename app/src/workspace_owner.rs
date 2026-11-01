//! The only process allowed to open the semantic database of a workspace.
//! Clients hold a connection, not a PID lease. EOF releases their engine sessions.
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

const PROTOCOL: u32 = 2;
fn compatibility(workspace: &Workspace) -> Value {
    json!([
        PROTOCOL,
        typeql_core::ENGINE_HASH,
        env!("TYPEQL_APP_HASH"),
        crate::platform::normalized(&workspace.root),
        crate::platform::normalized(&workspace.library),
        workspace.entrypoint,
        crate::platform::normalized(&workspace.store_path())
    ])
}
fn read(stream: &Stream) -> Result<Value, String> {
    // No buffered read-ahead: connect replies are immediately followed by binary IPC.
    protocol::read_message(&mut BufReader::with_capacity(1, stream))?
        .ok_or_else(|| "Workspace owner disconnected".into())
}
fn write(stream: &Stream, value: &Value) -> Result<(), String> {
    protocol::write_message(&mut &*stream, value)
}
fn result(value: Value) -> Result<Value, String> {
    if let Some(error) = value["error"].as_str() {
        Err(error.into())
    } else {
        Ok(value["result"].clone())
    }
}
fn private_file(path: &Path) -> Result<File, String> {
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
    _launch_inputs: Option<crate::input_provider::Provider>,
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
    pub fn connect(workspace: &Workspace) -> Result<Self, String> {
        let directory = workspace.root.join(".typeql");
        local_transport::private_directory(&directory)?;
        let startup = private_file(&directory.join("workspace-owner-start.lock"))?;
        startup.lock().map_err(|e| e.to_string())?;
        let metadata = directory.join("workspace-owner.json");
        let mut launched = false;
        let mut launch_inputs = None;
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
                                stream
                                    .set_read_timeout(Some(Duration::from_secs(30)))
                                    .map_err(|e| e.to_string())?;
                                write(
                                    &stream,
                                    &json!({"token":token,"compatibility":compatibility(workspace),"method":"hold"}),
                                )?;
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
                                    _lifetime: Arc::new(Lifetime {
                                        hold: stream,
                                        _launch_inputs: launch_inputs.take(),
                                    }),
                                });
                            }
                        }
                    }
                }
            }
            if !launched {
                let lock = private_file(&directory.join("workspace-owner.lock"))?;
                if lock.try_lock().is_ok() {
                    drop(lock);
                    let log = fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(directory.join("workspace-owner.log"))
                        .map_err(|e| e.to_string())?;
                    let mut command = Command::new(crate::platform::worker_binary()?);
                    command.env_clear();
                    for name in [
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
                        "TYPEQL_LSP_EVALUATION_TIMEOUT_SECONDS",
                        "TYPEQL_STORAGE_TRACE",
                        "TYPEQL_WORKER_TIMEOUT_SECONDS",
                        "TYPEQL_RECALCULATION_TIMEOUT_SECONDS",
                        "TYPEQL_EXPLORER_TIMEOUT_SECONDS",
                        "TYPEQL_PREVIEW_DIR",
                        "SNOWFLAKE_ACCOUNT",
                        "SNOWFLAKE_USER",
                        "SNOWFLAKE_DATABASE",
                        "SNOWFLAKE_SCHEMA",
                        "SNOWFLAKE_WAREHOUSE",
                        "SNOWFLAKE_ROLE",
                        "SNOWFLAKE_PRIVATE_KEY",
                        "SNOWFLAKE_PRIVATE_KEY_PASSPHRASE",
                    ] {
                        if let Some(value) = std::env::var_os(name) {
                            command.env(name, value);
                        }
                    }
                    let inputs = crate::input_provider::Provider::start(
                        &workspace.root,
                        &format!("owner-launch:{}", uuid::Uuid::new_v4()),
                    )?;
                    command.env(
                        "TYPEQL_INPUT_PROVIDER",
                        json!({"provider":inputs.descriptor}).to_string(),
                    );
                    launch_inputs = Some(inputs);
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
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                    launched = true;
                }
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
                // A subscription can be silent throughout a large publication.
                // Its lifetime is the connection, not an ordinary RPC deadline.
                "subscribe" => None,
                "read_model" => Some(Duration::from_millis(1500)),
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
        result(read(&self.open(method, params)?)?)
    }
    pub fn call_cancellable(
        &self,
        method: &str,
        params: Value,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Value, String> {
        let stream = self.open(method, params)?;
        stream.set_nonblocking(true).map_err(|e| e.to_string())?;
        loop {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                return Err(crate::worker::REQUEST_CANCELLED.into());
            }
            match local_transport::peek(&stream, &mut [0]) {
                Ok(0) => return Err("Workspace owner disconnected".into()),
                Ok(_) => {
                    stream.set_nonblocking(false).map_err(|e| e.to_string())?;
                    return result(read(&stream)?);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                Err(error) => return Err(error.to_string()),
            }
        }
    }
    pub fn wait(&self, cancel: impl Fn() -> bool) -> Result<(), String> {
        let stream = self.open("wait", Value::Null)?;
        stream.set_nonblocking(true).map_err(|e| e.to_string())?;
        let mut byte = [0];
        loop {
            if cancel() {
                return Err(crate::worker::REQUEST_CANCELLED.into());
            }
            match local_transport::peek(&stream, &mut byte) {
                Ok(0) => return Err("Workspace owner disconnected".into()),
                Ok(_) => {
                    stream.set_nonblocking(false).map_err(|e| e.to_string())?;
                    return result(read(&stream)?).map(|_| ());
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(e) => return Err(e.to_string()),
            }
        }
    }
    pub fn endpoint(&self) -> Result<crate::engine_host::Endpoint, String> {
        self.endpoint_cancellable(|| false)
    }
    pub(crate) fn endpoint_cancellable(
        &self,
        cancel: impl Fn() -> bool,
    ) -> Result<crate::engine_host::Endpoint, String> {
        let stream = self.open("connect", Value::Null)?;
        stream.set_nonblocking(true).map_err(|e| e.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if cancel() {
                return Err(crate::worker::REQUEST_CANCELLED.into());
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
                Err(e) => return Err(e.to_string()),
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
    let Ok(mut tcp_read) = tcp.try_clone() else {
        return;
    };
    let Ok(mut unix_write) = unix.try_clone() else {
        return;
    };
    let other = std::thread::spawn(move || {
        let _ = std::io::copy(&mut tcp_read, &mut unix_write);
        let _ = unix_write.shutdown(Shutdown::Write);
    });
    let _ = std::io::copy(&mut unix, &mut tcp);
    let _ = tcp.shutdown(Shutdown::Both);
    let _ = unix.shutdown(Shutdown::Both);
    let _ = other.join();
}
#[derive(Default)]
struct Context {
    sessions: HashSet<u64>,
    pools: HashMap<u64, u64>,
}
type Owners = Arc<Mutex<HashMap<String, Context>>>;
#[derive(Default)]
struct Service {
    stop: std::sync::atomic::AtomicBool,
    connections: Mutex<HashMap<u64, Stream>>,
    web: Mutex<Option<crate::web::owned::Service>>,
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
                self.host.disconnect(session);
            }
            for pool in context.pools.values() {
                self.host.release_pool(*pool);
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
    // Keep only values actually requested while the launching client is alive.
    // Configure before starting semantic/HTTP workers; the new endpoint is not yet used.
    let _model_inputs = if let Ok(source) = std::env::var("TYPEQL_INPUT_PROVIDER") {
        let source: Value = serde_json::from_str(&source).map_err(|e| e.to_string())?;
        let provider = crate::input_provider::Provider::cached(&workspace.root, source)?;

        Some(provider)
    } else {
        None
    };
    let model = ModelBuilder::owned_with_inputs(
        workspace.clone(),
        _model_inputs
            .as_ref()
            .map(|provider| json!({"provider":provider.descriptor})),
    )?;
    model.register_owner();
    let service = Arc::new(Service::default());
    let owners: Owners = Default::default();
    let mut idle = Instant::now();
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
                service
                    .connections
                    .lock()
                    .unwrap()
                    .insert(id, stream.try_clone().map_err(|e| e.to_string())?);
                let service = service.clone();
                tasks.push(std::thread::spawn(move || {
                    let _connection = Connection {
                        id,
                        service: service.clone(),
                    };
                    let _ = handle(stream, &token, &workspace, model, owners, service);
                }));
                idle = Instant::now();
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                local_transport::wait_for_connection(&listener, Duration::from_millis(10))
                    .map_err(|e| e.to_string())?;
            }
            Err(e) => return Err(e.to_string()),
        }
        let web_used = service
            .web
            .lock()
            .unwrap()
            .as_ref()
            .map(|web| web.activity.last_used());
        if let Some(used) = web_used {
            idle = idle.max(used);
        }
        if !owners.lock().unwrap().is_empty() || !tasks.is_empty() {
            idle = Instant::now();
        }
        // Keep the saved model warm between sequential commands. No client can
        // prolong another client's context; only its own live hold connection can.
        if idle.elapsed() >= Duration::from_secs(30) {
            journal.reason("idle timeout");
            break;
        }
    }
    if service.stop.load(std::sync::atomic::Ordering::Acquire) {
        journal.reason("explicit stop request");
    }
    for stream in service.connections.lock().unwrap().values() {
        let _ = stream.shutdown(Shutdown::Both);
    }
    service.web.lock().unwrap().take();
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
    if request["compatibility"] != compatibility(workspace) {
        return write(
            &stream,
            &json!({"error":"Incompatible workspace owner protocol, engine or SDK. Close clients and stop the owner explicitly before upgrading."}),
        );
    }
    let method = request["method"].as_str().unwrap_or("");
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
        return write(&stream, &json!({"error":"Client context closed"}));
    }
    let params = &request["params"];
    if method == "subscribe" {
        let (send, receive) = std::sync::mpsc::channel();
        let _subscription = model.subscribe(Arc::new(move |value| {
            let _ = send.send(value);
        }));
        stream.set_nonblocking(true).map_err(|e| e.to_string())?;
        loop {
            if matches!(local_transport::peek(&stream, &mut [0]), Ok(0))
                || !owners.lock().unwrap().contains_key(owner)
            {
                return Ok(());
            }
            if let Ok(value) = receive.recv_timeout(Duration::from_millis(20)) {
                stream.set_nonblocking(false).map_err(|e| e.to_string())?;
                write(&stream, &value)?;
                stream.set_nonblocking(true).map_err(|e| e.to_string())?;
            }
        }
    }
    let session = params["session"].as_u64().unwrap_or(0);
    if matches!(method, "bind" | "disconnect" | "script" | "observed")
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
    static NEXT_POOL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let pool = if matches!(method, "bind" | "context_inputs_changed") {
        *owners
            .lock()
            .unwrap()
            .get_mut(owner)
            .ok_or("Client context closed")?
            .pools
            .entry(params["pool"].as_u64().unwrap_or(0))
            .or_insert_with(|| NEXT_POOL.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    } else {
        0
    };
    let answer: Result<Value, String> = (|| match method {
        "context_inputs_changed" => model
            .host
            .signal_buffers(pool, params["buffers"].clone())
            .map(|_| json!(true)),
        "require_modules" => {
            let modules = serde_json::from_value(params.clone()).map_err(|e| e.to_string())?;
            model.require_modules(modules).map(|_| json!(true))
        }
        "read_model" => {
            let pool = owners
                .lock()
                .unwrap()
                .get(owner)
                .and_then(|context| {
                    context
                        .pools
                        .get(&params["pool"].as_u64().unwrap_or(0))
                        .copied()
                })
                .unwrap_or(0);
            model.host.read_model(pool, params.clone())
        }
        "explorer" => {
            let mut web = service.web.lock().unwrap();
            if web.as_ref().is_some_and(|service| service.is_finished()) {
                web.take();
            }
            if web.is_none() {
                *web = Some(crate::web::owned::Service::start(&workspace.root)?);
            }
            web.as_ref().unwrap().ensure_current(&workspace.root)?;
            serde_json::to_value(&web.as_ref().unwrap().explorer).map_err(|e| e.to_string())
        }
        "connect" => {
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
                relay(
                    stream.try_clone().map_err(|e| e.to_string())?,
                    endpoint.stream,
                );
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
        "bind" => {
            let environment = params["environment"].clone();
            model
                .host
                .bind_context(
                    session,
                    params["buffers"].clone(),
                    params["isolated"].as_bool().unwrap_or(false),
                    pool,
                    environment,
                )
                .recv()
                .map_err(|e| e.to_string())?
                .map(|id| json!(id))
        }
        "disconnect" => {
            model.host.disconnect(session);
            if let Some(context) = owners.lock().unwrap().get_mut(owner) {
                context.sessions.remove(&session);
            }
            Ok(Value::Null)
        }
        "release_pool" => {
            if let Some(pool) = owners
                .lock()
                .unwrap()
                .get_mut(owner)
                .and_then(|context| context.pools.remove(&params["pool"].as_u64().unwrap_or(0)))
            {
                model.host.release_pool(pool);
            }
            Ok(Value::Null)
        }
        "wait" => {
            stream.set_nonblocking(true).map_err(|e| e.to_string())?;
            model.wait(|| matches!(local_transport::peek(&stream, &mut [0]), Ok(0)))?;
            stream.set_nonblocking(false).map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "saved" => {
            model.did_save(&workspace.root);
            Ok(Value::Null)
        }
        "stats" => model.host.stats(),
        "model_state" => Ok(json!({"ready":model.ready_hint()})),
        "module_failures" => model.module_failures().map(|failures| json!(failures)),
        "environment_names" => model.host.environment_names(),
        "observed" => model.host.observed_inputs(session),
        "script" => {
            let environment = params["environment"].clone();
            model
                .host
                .bind_script_context(session, environment)
                .map(|id| json!(id))
        }
        "inputs" => model.input_version().map(|value| json!(value)),
        "definition" => {
            let pool = owners.lock().unwrap().get(owner).and_then(|context| {
                context
                    .pools
                    .get(&params["pool"].as_u64().unwrap_or(0))
                    .copied()
            });
            match pool {
                Some(pool) => model.host.ready_definition(
                    pool,
                    params["buffers"].clone(),
                    params["path"]
                        .as_str()
                        .ok_or("Missing definition path")?
                        .into(),
                    params["offset"].as_u64().ok_or("Missing probe offset")?,
                    params["name"].as_str().ok_or("Missing identifier")?,
                ),
                None => Ok(Value::Null),
            }
        }
        _ => Err(format!("Unknown workspace owner operation: {method}")),
    })();
    if method == "connect" && answer.is_ok() {
        return Ok(());
    }
    write(
        &stream,
        &match answer {
            Ok(value) => json!({"result":value}),
            Err(error) => json!({"error":error}),
        },
    )
}

fn socket_address(directory: &Path) -> Result<String, String> {
    #[cfg(unix)]
    {
        Ok(
            local_transport::socket_path(directory, "workspace-owner.sock")?
                .to_string_lossy()
                .into_owned(),
        )
    }
    #[cfg(windows)]
    {
        Ok(format!(
            r"\\.\pipe\typeql-owner-{}",
            crate::web::settings::hash(directory.to_string_lossy().as_bytes())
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
    let address=info["address"].as_str().filter(|s|is_local_address(s)).ok_or("Legacy TCP owner: close its clients and stop that owner process explicitly before upgrading")?;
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
    result(read(&stream)?)?;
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
mod tests {
    use super::*;
    #[test]
    fn client_sends_only_observed_environment_digests_after_peer_verification() {
        use sha2::{Digest, Sha256};
        let root = std::env::temp_dir().join(format!("typeql-owner-wire-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("typeql.json"), "{}").unwrap();
        let workspace = Workspace::load(&root).unwrap();
        let directory = root.join(".typeql");
        local_transport::private_directory(&directory).unwrap();
        let lock = private_file(&directory.join("workspace-owner.lock")).unwrap();
        lock.lock().unwrap();
        let address = socket_address(&directory).unwrap();
        let listener = Listener::bind(&address).unwrap();
        fs::write(
            directory.join("workspace-owner.json"),
            json!({"address":address,"token":"test-capability","pid":std::process::id()})
                .to_string(),
        )
        .unwrap();
        let server = std::thread::spawn(move || {
            let (hold, _) = listener.accept().unwrap();
            #[cfg(target_os = "linux")]
            assert!(local_transport::verify(&hold, std::process::id().wrapping_add(1)).is_err());
            let request = read(&hold).unwrap();
            assert_eq!(request["method"], "hold");
            assert!(request.get("environment").is_none());
            write(&hold, &json!({"result":"client-context"})).unwrap();
            let (names, _) = listener.accept().unwrap();
            assert_eq!(read(&names).unwrap()["method"], "environment_names");
            write(&names, &json!({"result":["OBSERVED","ABSENT"]})).unwrap();
            let (script, _) = listener.accept().unwrap();
            let request = read(&script).unwrap();
            assert_eq!(request["method"], "script");
            assert_eq!(
                request["params"]["environment"],
                json!({"hashes":{"OBSERVED":format!("{:x}",Sha256::digest(b"private-value")),"ABSENT":null}})
            );
            assert!(!request.to_string().contains("unused-secret"));
            write(&script, &json!({"result":7})).unwrap();
            let (engine, _) = listener.accept().unwrap();
            assert_eq!(read(&engine).unwrap()["method"], "connect");
            write(&engine, &json!({"result":{"session":42}})).unwrap();
        });
        let client = Client::connect(&workspace).unwrap();
        let host = crate::engine_host::Host::remote(client.clone());
        assert_eq!(
            host.bind_script_environment(
                1,
                json!({"OBSERVED":"private-value","UNUSED":"unused-secret"})
            )
            .unwrap(),
            7
        );
        let endpoint = client.endpoint().unwrap();
        assert_eq!(endpoint.session, 42);
        assert_eq!(endpoint.stream.read_timeout().unwrap(), None);
        assert_eq!(endpoint.stream.write_timeout().unwrap(), None);
        drop(host);
        server.join().unwrap();
        drop(lock);
        fs::remove_dir_all(root).unwrap();
    }
}
