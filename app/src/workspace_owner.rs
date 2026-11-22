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

const PROTOCOL: u32 = 3;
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
    operation_result(value).map_err(String::from)
}
fn operation_result(value: Value) -> Result<Value, RequestFailure> {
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
                        "TYPEQL_REBUILD_TIMEOUT_SECONDS",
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
                "rebuild" | "wait" | "execute_saved" => None,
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
                    return operation_result(read(&stream)?);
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
    web: Mutex<Option<crate::web::owned::Service>>,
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
                "execute_saved" => {
                    let request = serde_json::from_value(params.clone())
                        .map_err(|error| error.to_string())?;
                    let peer = PeerWatch::start(&stream, &model)?;
                    Ok(crate::saved::wire(
                        model.execute_saved(request, || peer.gone())?,
                    )?)
                }
                "report" => Ok(model.report()?),
                "rebuild" => model.rebuild(|| false),
                "explorer" => {
                    let mut web = service.web.lock().unwrap();
                    crate::saved::catch_request_panic("Explorer startup", || {
                        if web.as_ref().is_some_and(|service| service.is_finished()) {
                            web.take();
                        }
                        if web.is_none() {
                            *web = Some(crate::web::owned::Service::start(&workspace.root)?);
                        }
                        let active = web.as_ref().unwrap();
                        active.ensure_current(&workspace.root)?;
                        serde_json::to_value(&active.explorer).map_err(|e| e.to_string().into())
                    })?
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

                "environment_names" => Ok(json!(model.host.environment_names()?)),
                "script" => {
                    let environment = params["environment"].clone();
                    Ok(json!(model
                        .host
                        .bind_script_context(session, environment)?))
                }
                "inputs" => Ok(json!(model.input_version()?)),
                _ => Err(format!("Unknown workspace owner operation: {method}").into()),
            }
        })
        .and_then(|answer| answer);
    if method == "connect" && answer.is_ok() {
        return Ok(());
    }
    write(
        &stream,
        &match answer {
            Ok(value) => json!({"result":value}),
            Err(error) => json!({"error":error.message,"reason":error.reason,"data":error.data}),
        },
    )
}

#[cfg(all(test, unix))]
#[test]
fn panicking_owner_handler_does_not_stop_later_requests_or_rebuilds() {
    let fixture = crate::model_builder::tests::Fixture::new();
    let workspace = Workspace::load(&fixture.root).unwrap();
    let baseline = fixture.model.rebuild(|| false).unwrap();
    let owners: Owners = Default::default();
    owners
        .lock()
        .unwrap()
        .insert("test-client".into(), Context::default());
    let service = Arc::new(Service::default());
    let request = |method: &str| {
        let (client, server) = Stream::pair().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        write(
            &client,
            &json!({
                "token":"test-token", "compatibility":compatibility(&workspace),
                "owner":"test-client", "method":method
            }),
        )
        .unwrap();
        let (workspace, model, owners, service) = (
            workspace.clone(),
            fixture.model.clone(),
            owners.clone(),
            service.clone(),
        );
        let connection = std::thread::spawn(move || {
            handle(server, "test-token", &workspace, model, owners, service)
        });
        (read(&client), connection.join())
    };
    service
        .panic_in_request
        .store(true, std::sync::atomic::Ordering::Release);
    let (failed, connection) = request("wait");
    assert!(!service
        .panic_in_request
        .load(std::sync::atomic::Ordering::Acquire));
    let (report, report_connection) = request("report");
    report_connection.unwrap().unwrap();
    connection.unwrap().unwrap();
    let failure = operation_result(failed.unwrap()).unwrap_err();
    assert_eq!(failure.reason, crate::saved::FailureReason::Internal);
    assert!(failure.message.contains("injected owner request panic"));
    assert_eq!(report.unwrap()["result"]["revision"], baseline["revision"]);

    let path = fixture.root.join("project.lua");
    fs::write(
        &path,
        "local tq=require('typeql');tq.namespace('fixture').edited=tq.Number;return true",
    )
    .unwrap();
    fixture.model.did_save(&path).unwrap();
    let (rebuilt, connection) = request("rebuild");
    connection.unwrap().unwrap();
    assert!(rebuilt.unwrap()["result"]["revision"].as_u64() > baseline["revision"].as_u64());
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
