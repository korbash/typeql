//! The only process allowed to open the semantic database of a workspace.
//! Clients hold a connection, not a PID lease. EOF releases their engine sessions.
use crate::{model_builder::ModelBuilder, protocol, workspace::Workspace};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{BufReader, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    path::Path,
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const PROTOCOL: u32 = 1;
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
fn read(stream: &TcpStream) -> Result<Value, String> {
    // No buffered read-ahead: connect replies are immediately followed by binary IPC.
    protocol::read_message(&mut BufReader::with_capacity(1, stream))?
        .ok_or_else(|| "Workspace owner disconnected".into())
}
fn write(stream: &TcpStream, value: &Value) -> Result<(), String> {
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
        options.mode(0o600);
    }
    options.open(path).map_err(|e| e.to_string())
}
struct Lifetime {
    hold: TcpStream,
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
    compatibility: Value,
    owner: String,
    _lifetime: Arc<Lifetime>,
}
impl Client {
    pub fn connect(workspace: &Workspace) -> Result<Self, String> {
        let directory = workspace.root.join(".typeql");
        fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
        let startup = private_file(&directory.join("workspace-owner-start.lock"))?;
        startup.lock().map_err(|e| e.to_string())?;
        let metadata = directory.join("workspace-owner.json");
        let mut launched = false;
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Ok(bytes) = fs::read(&metadata) {
                if let Ok(info) = serde_json::from_slice::<Value>(&bytes) {
                    if let (Some(address), Some(token)) =
                        (info["address"].as_str(), info["token"].as_str())
                    {
                        if let Ok(stream) = TcpStream::connect(address) {
                            stream
                                .set_read_timeout(Some(Duration::from_secs(30)))
                                .map_err(|e| e.to_string())?;
                            write(
                                &stream,
                                &json!({"token":token,"compatibility":compatibility(workspace),"method":"hold","environment":std::env::vars().collect::<std::collections::BTreeMap<_,_>>()}),
                            )?;
                            let owner = result(read(&stream)?)?
                                .as_str()
                                .ok_or("Invalid owner identity")?
                                .to_owned();
                            stream.set_nonblocking(true).map_err(|e| e.to_string())?;
                            return Ok(Self {
                                address: address.into(),
                                token: token.into(),
                                compatibility: compatibility(workspace),
                                owner,
                                _lifetime: Arc::new(Lifetime { hold: stream }),
                            });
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
                    let mut child = command.spawn().map_err(|e| e.to_string())?;
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                }
                launched = true;
            }
            if Instant::now() >= deadline {
                return Err("Workspace owner did not start; inspect .typeql/workspace-owner.log. An existing owner is never stopped automatically.".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    pub fn open(&self, method: &str, params: Value) -> Result<TcpStream, String> {
        let stream = TcpStream::connect(&self.address).map_err(|e| e.to_string())?;
        stream.set_nodelay(true).map_err(|e| e.to_string())?;
        write(
            &stream,
            &json!({"token":self.token,"compatibility":self.compatibility,"owner":self.owner,"method":method,"params":params}),
        )?;
        Ok(stream)
    }
    pub fn is_alive(&self) -> bool {
        match self._lifetime.hold.peek(&mut [0]) {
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
            match stream.peek(&mut [0]) {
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
            match stream.peek(&mut byte) {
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
        let stream = self.open("connect", Value::Null)?;
        let info = result(read(&stream)?)?;
        let session = info["session"].as_u64().ok_or("Invalid engine session")?;
        #[cfg(unix)]
        {
            let (local, peer) =
                std::os::unix::net::UnixStream::pair().map_err(|e| e.to_string())?;
            std::thread::spawn(move || relay(stream, peer));
            Ok(crate::engine_host::Endpoint {
                session,
                stream: local,
            })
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
fn relay(mut tcp: TcpStream, mut unix: std::os::unix::net::UnixStream) {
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
    environment: Value,
}
type Owners = Arc<Mutex<HashMap<String, Context>>>;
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
    let directory = workspace.root.join(".typeql");
    fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    let _lock = private_file(&directory.join("workspace-owner.lock"))?;
    _lock
        .try_lock()
        .map_err(|_| "A workspace owner is already running".to_owned())?;
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let metadata = directory.join("workspace-owner.json");
    let mut file = private_file(&metadata)?;
    file.set_len(0).map_err(|e| e.to_string())?;
    file.write_all(json!({"address":listener.local_addr().map_err(|e|e.to_string())?.to_string(),"token":token,"pid":std::process::id()}).to_string().as_bytes()).map_err(|e|e.to_string())?;
    let model = ModelBuilder::owned(workspace.clone())?;
    let owners: Owners = Default::default();
    let mut idle = Instant::now();
    let mut tasks = Vec::new();
    loop {
        tasks.retain(|task: &std::thread::JoinHandle<()>| !task.is_finished());
        match listener.accept() {
            Ok((stream, _)) => {
                let (token, workspace, model, owners) = (
                    token.clone(),
                    workspace.clone(),
                    model.clone(),
                    owners.clone(),
                );
                tasks.push(std::thread::spawn(move || {
                    let _ = handle(stream, &token, &workspace, model, owners);
                }));
                idle = Instant::now();
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10))
            }
            Err(e) => return Err(e.to_string()),
        }
        if !owners.lock().unwrap().is_empty() || !tasks.is_empty() {
            idle = Instant::now();
        }
        // Keep the saved model warm between sequential commands. No client can
        // prolong another client's context; only its own live hold connection can.
        if idle.elapsed() >= Duration::from_secs(30) {
            break;
        }
    }
    model.shutdown();
    let _ = fs::remove_file(metadata);
    Ok(0)
}
fn handle(
    stream: TcpStream,
    token: &str,
    workspace: &Workspace,
    model: Arc<ModelBuilder>,
    owners: Owners,
) -> Result<(), String> {
    let request = read(&stream)?;
    if request["token"] != token {
        return Err("Invalid owner capability".into());
    }
    if request["compatibility"] != compatibility(workspace) {
        return write(
            &stream,
            &json!({"error":"Incompatible workspace owner protocol, engine or SDK. Close clients and stop the owner explicitly before upgrading."}),
        );
    }
    let method = request["method"].as_str().unwrap_or("");
    if method == "hold" {
        let owner = uuid::Uuid::new_v4().to_string();
        owners.lock().unwrap().insert(
            owner.clone(),
            Context {
                environment: request["environment"].clone(),
                ..Default::default()
            },
        );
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
            if matches!(stream.peek(&mut [0]), Ok(0)) || !owners.lock().unwrap().contains_key(owner)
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
    if matches!(method, "bind" | "disconnect" | "script")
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
    let pool = if method == "bind" {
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
            let environment = if params["environment"].is_object() {
                params["environment"].clone()
            } else {
                owners
                    .lock()
                    .unwrap()
                    .get(owner)
                    .ok_or("Client context closed")?
                    .environment
                    .clone()
            };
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
            model.wait(|| matches!(stream.peek(&mut [0]), Ok(0)))?;
            stream.set_nonblocking(false).map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "saved" => {
            model.did_save(&workspace.root);
            Ok(Value::Null)
        }
        "stats" => model.host.stats(),
        "script" => {
            let environment = if params["environment"].is_object() {
                params["environment"].clone()
            } else {
                owners
                    .lock()
                    .unwrap()
                    .get(owner)
                    .ok_or("Client context closed")?
                    .environment
                    .clone()
            };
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
