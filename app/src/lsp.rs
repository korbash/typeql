//! Protocol handling stays responsive while the two semantic workers evaluate.
use crate::{
    live,
    model_builder::ModelBuilder,
    protocol::{self, Explorer},
    requests::{self, Document},
    syntax,
    worker::{Worker, REQUEST_CANCELLED},
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{BufRead, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicI64, Ordering},
        mpsc, Arc, Mutex, RwLock,
    },
};

struct Control {
    id: Value,
    cancel: Arc<AtomicBool>,
    reason: AtomicI64,
    replied: AtomicBool,
}
type Pending = Arc<Mutex<HashMap<String, Arc<Control>>>>;
fn cancel_requests<W: Write>(
    pending: &Pending,
    output: &Arc<Mutex<W>>,
    matches: impl Fn(&Control) -> bool,
    code: i64,
) -> Result<(), String> {
    let mut active = pending.lock().unwrap();
    let keys: Vec<_> = active
        .iter()
        .filter(|(_, v)| matches(v))
        .map(|(k, _)| k.clone())
        .collect();
    for key in keys {
        let control = active.remove(&key).unwrap();
        control.reason.store(code, Ordering::Release);
        control.cancel.store(true, Ordering::Release);
        if !control.replied.swap(true, Ordering::AcqRel) {
            protocol::write_message(
                &mut *output.lock().unwrap(),
                &error(
                    control.id.clone(),
                    code,
                    if code == -32801 {
                        "Document changed"
                    } else {
                        "Request cancelled"
                    },
                ),
            )?;
        }
    }
    Ok(())
}
fn response(id: Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":result})
}
fn error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message.into()}})
}
struct Job {
    id: Value,
    method: String,
    params: Value,
    documents: HashMap<String, Document>,
    control: Arc<Control>,
}
enum Work {
    Prepare,
    Request(Box<Job>),
}
struct Queue {
    sender: Option<mpsc::SyncSender<Work>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
#[derive(Clone, Default)]
struct HostControl {
    model: Arc<Mutex<Option<Arc<ModelBuilder>>>>,
    progress_allowed: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    progress_state: Arc<Mutex<(Option<bool>, Vec<Value>)>>,
}
impl Queue {
    fn start<W: Write + Send + 'static>(
        root: PathBuf,
        output: Arc<Mutex<W>>,
        pending: Pending,
        explorer: Arc<RwLock<Option<Explorer>>>,
        restricted: bool,
        host_control: HostControl,
    ) -> Self {
        let HostControl {
            model,
            progress_allowed,
            stopping,
            progress_state,
        } = host_control;
        // Bound outstanding work even if a client sends requests faster than Lua.
        let (sender, receiver) = mpsc::sync_channel::<Work>(64);
        let thread = std::thread::spawn(move || {
            // This stable thread also spawns the process (Linux PDEATHSIG owner).
            let mut worker = Worker::default();
            if restricted {
                worker.configure_editor_policy();
            }
            for work in receiver {
                if stopping.load(Ordering::Acquire) {
                    continue;
                }
                if worker.runtime_missing() {
                    let result = (|| {
                        let mut slot = model.lock().unwrap();
                        if slot.is_none() {
                            let runtime =
                                ModelBuilder::shared(crate::workspace::Workspace::load(&root)?)?;
                            let target = output.clone();
                            let progress_allowed = progress_allowed.clone();
                            let progress_state = progress_state.clone();
                            runtime.subscribe(Arc::new(move |message| {
                                if matches!(
                                    message["method"].as_str(),
                                    Some("$/progress" | "window/workDoneProgress/create")
                                ) && !progress_allowed.load(Ordering::Acquire)
                                {
                                    return;
                                }
                                if message["method"] == "$/progress" {
                                    let mut state = progress_state.lock().unwrap();
                                    match state.0 {
                                        None => {
                                            state.1.push(message);
                                            return;
                                        }
                                        Some(false) => return,
                                        Some(true) => {}
                                    }
                                }
                                let _ =
                                    protocol::write_message(&mut *target.lock().unwrap(), &message);
                            }));
                            *slot = Some(runtime);
                        }
                        worker.attach(slot.as_ref().unwrap().clone());
                        if stopping.load(Ordering::Acquire) {
                            slot.as_ref().unwrap().shutdown();
                        }
                        Ok::<_, String>(())
                    })();
                    if let Err(error) = result {
                        eprintln!("typeql-lsp: cannot start engine host: {error}");
                        let _ = protocol::write_message(
                            &mut *output.lock().unwrap(),
                            &json!({"jsonrpc":"2.0","method":"window/logMessage","params":{"type":1,"message":format!("TypeQL engine host failed: {error}")}}),
                        );
                    }
                }
                let job = match work {
                    Work::Prepare => {
                        worker.set_cancellation(stopping.clone());
                        worker.prepare(&root, explorer.read().unwrap().as_ref());
                        continue;
                    }
                    Work::Request(job) => job,
                };
                worker.set_cancellation(job.control.cancel.clone());
                let result = if job.control.cancel.load(Ordering::Acquire) {
                    Err(REQUEST_CANCELLED.into())
                } else {
                    let explorer = explorer.read().unwrap().clone();
                    if job.method == "typeql/explorer" {
                        let mut packet = job.params;
                        if packet.get("buffers").is_none() {
                            packet["buffers"] = json!(job
                                .documents
                                .iter()
                                .map(|(uri, d)| json!({"uri":uri,"source":d.text}))
                                .collect::<Vec<_>>());
                        }
                        requests::evaluate_explorer(&mut worker, &root, packet, explorer.as_ref())
                    } else {
                        let operation = job.method.rsplit('/').next().unwrap();
                        requests::evaluate_request(
                            &mut worker,
                            &root,
                            &job.documents,
                            operation,
                            &job.params,
                            explorer.as_ref(),
                        )
                    }
                };
                // Serialize completion with cancellation and ID reuse. A cancelled
                // request always receives the LSP cancellation error, even if its
                // evaluation happened to finish at the same time.
                let mut active = pending.lock().unwrap();
                if !job.control.replied.swap(true, Ordering::AcqRel) {
                    let reason = job.control.reason.load(Ordering::Acquire);
                    let message = if reason != 0 {
                        error(job.id.clone(), reason, "Request cancelled")
                    } else {
                        match result {
                            Ok(value) => response(job.id.clone(), value),
                            Err(failure) if job.method == "typeql/explorer" => {
                                error(job.id.clone(), -32603, failure)
                            }
                            Err(failure) => {
                                if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
                                    eprintln!("typeql-lsp: {} failed: {failure}", job.method);
                                }
                                response(
                                    job.id.clone(),
                                    if job.method == "textDocument/completion" {
                                        json!([])
                                    } else {
                                        Value::Null
                                    },
                                )
                            }
                        }
                    };
                    if protocol::write_message(&mut *output.lock().unwrap(), &message).is_err() {
                        break;
                    }
                }
                let key = job.id.to_string();
                if active
                    .get(&key)
                    .is_some_and(|c| Arc::ptr_eq(c, &job.control))
                {
                    active.remove(&key);
                }
            }
        });
        Self {
            sender: Some(sender),
            thread: Some(thread),
        }
    }
    fn prepare(&self) {
        let _ = self.sender.as_ref().unwrap().try_send(Work::Prepare);
    }
    fn submit(&self, job: Job) -> Result<(), Value> {
        self.sender
            .as_ref()
            .unwrap()
            .try_send(Work::Request(Box::new(job)))
            .map_err(|e| match e {
                mpsc::TrySendError::Full(Work::Request(job))
                | mpsc::TrySendError::Disconnected(Work::Request(job)) => job.id,
                _ => unreachable!(),
            })
    }
}
impl Drop for Queue {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
struct CancelAll(Pending);
impl Drop for CancelAll {
    fn drop(&mut self) {
        for cancel in self.0.lock().unwrap().values() {
            cancel.cancel.store(true, Ordering::Release);
        }
    }
}
fn start_explorer(root: &Path) -> Option<Explorer> {
    if std::env::var("TYPEQL_EXPLORER_AUTOSTART")
        .or_else(|_| std::env::var("TYPEQL_PREVIEW_AUTOSTART"))
        .as_deref()
        == Ok("0")
    {
        return None;
    }
    match crate::web::start(root) {
        Ok(value) => {
            eprintln!("typeql-lsp: Explorer ready at {}", value.url);
            Some(value)
        }
        Err(failure) => {
            eprintln!("typeql-lsp: Explorer unavailable: {failure}");
            None
        }
    }
}

pub fn serve<W: Write + Send + 'static>(
    root: PathBuf,
    input: &mut impl BufRead,
    output: W,
) -> Result<i32, String> {
    let output = Arc::new(Mutex::new(output));
    let pending: Pending = Default::default();
    let explorer = Arc::new(RwLock::new(None));
    let documents: live::Documents = Default::default();
    let model: Arc<Mutex<Option<Arc<ModelBuilder>>>> = Default::default();
    let progress_allowed = Arc::new(AtomicBool::new(false));
    let stopping = Arc::new(AtomicBool::new(false));
    let progress_state: Arc<Mutex<(Option<bool>, Vec<Value>)>> = Default::default();
    let host_control = HostControl {
        model: model.clone(),
        progress_allowed: progress_allowed.clone(),
        stopping: stopping.clone(),
        progress_state: progress_state.clone(),
    };
    let bridge = if std::env::var("TYPEQL_EDITOR_BRIDGE").as_deref() != Ok("0") {
        Some(live::serve(&root, documents.clone())?)
    } else {
        None
    };
    let editor_queue = Queue::start(
        root.clone(),
        output.clone(),
        pending.clone(),
        explorer.clone(),
        true,
        host_control.clone(),
    );
    let explorer_queue = Queue::start(
        root.clone(),
        output.clone(),
        pending.clone(),
        explorer.clone(),
        false,
        host_control,
    );
    // Drop before queues on every exit path, including malformed input/EOF.
    let _cancellation = CancelAll(pending.clone());
    let mut shutdown = false;
    let mut explorer_started = false;
    while let Some(message) = protocol::read_message(input)? {
        if message.get("method").is_none() {
            if message["id"] == "typeql-model-progress" {
                let mut state = progress_state.lock().unwrap();
                state.0 = Some(message.get("error").is_none());
                for progress in state.1.drain(..) {
                    if message.get("error").is_none() {
                        protocol::write_message(&mut *output.lock().unwrap(), &progress)?;
                    }
                }
            }
            continue;
        }
        let method = message["method"].as_str().unwrap_or("");
        let id = message.get("id").cloned();
        let mut params = message.get("params").cloned().unwrap_or_else(|| json!({}));
        if params.is_null() {
            params = json!({});
        }
        if !params.is_object() {
            if let Some(id) = id {
                protocol::write_message(
                    &mut *output.lock().unwrap(),
                    &error(id, -32602, "Expected object parameters"),
                )?;
            }
            continue;
        }
        if params["editorProvider"].is_null() {
            if let Some(bridge) = &bridge {
                params["editorProvider"] = json!(bridge.endpoint);
            }
        }
        let mut reply = None;
        match method {
            "initialize" => {
                progress_allowed.store(
                    params.pointer("/capabilities/window/workDoneProgress")
                        == Some(&Value::Bool(true)),
                    Ordering::Release,
                );
                if let Some(id) = id {
                    reply = Some(response(
                        id,
                        json!({
                            "capabilities":{"completionProvider":{"triggerCharacters":[".",":"]},"hoverProvider":true,"definitionProvider":true,"textDocumentSync":{"openClose":true,"change":1,"save":true}},
                            "serverInfo":{"name":"typeql-lsp","version":env!("CARGO_PKG_VERSION")}
                        }),
                    ));
                }
            }
            "initialized" if !shutdown && !explorer_started => {
                explorer_started = true;
                editor_queue.prepare();
                explorer_queue.prepare();
                let root = root.clone();
                let target = explorer.clone();
                std::thread::spawn(move || {
                    *target.write().unwrap() = start_explorer(&root);
                });
            }
            "$/cancelRequest" => {
                if let Some(id) = params.get("id") {
                    cancel_requests(&pending, &output, |c| c.id == *id, -32800)?;
                }
            }
            "shutdown" => {
                shutdown = true;
                stopping.store(true, Ordering::Release);
                for flag in pending.lock().unwrap().values() {
                    flag.cancel.store(true, Ordering::Release);
                }
                if let Some(runtime) = model.try_lock().ok().and_then(|slot| slot.clone()) {
                    runtime.shutdown();
                }
                if let Some(id) = id {
                    reply = Some(response(id, Value::Null));
                }
            }
            "exit" => return Ok(if shutdown { 0 } else { 1 }),
            _ if shutdown => {
                if let Some(id) = id {
                    reply = Some(error(id, -32600, "Server is shutting down"));
                }
            }
            "textDocument/didOpen" => {
                if let (Some(uri), Some(text)) = (
                    params.pointer("/textDocument/uri").and_then(Value::as_str),
                    params.pointer("/textDocument/text").and_then(Value::as_str),
                ) {
                    cancel_requests(&pending, &output, |_| true, -32801)?;
                    documents.write().unwrap().insert(
                        uri.into(),
                        Document {
                            text: text.into(),
                            version: params
                                .pointer("/textDocument/version")
                                .and_then(Value::as_i64),
                            probe_offsets: syntax::probe_offsets(text).unwrap_or_default(),
                        },
                    );
                }
            }
            "textDocument/didChange" => {
                if let (Some(uri), Some(text)) = (
                    params.pointer("/textDocument/uri").and_then(Value::as_str),
                    params
                        .pointer("/contentChanges/0/text")
                        .and_then(Value::as_str),
                ) {
                    cancel_requests(&pending, &output, |_| true, -32801)?;
                    if let Some(doc) = documents.write().unwrap().get_mut(uri) {
                        doc.text = text.into();
                        doc.version = params
                            .pointer("/textDocument/version")
                            .and_then(Value::as_i64);
                        doc.probe_offsets = syntax::probe_offsets(text).unwrap_or_default();
                    }
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) {
                    cancel_requests(&pending, &output, |_| true, -32801)?;
                    if let Some(runtime) = model.try_lock().ok().and_then(|slot| slot.clone()) {
                        runtime.host.invalidate_overlays();
                    }
                    documents.write().unwrap().remove(uri);
                }
            }
            "textDocument/didSave" => {
                if let Some(path) = params
                    .pointer("/textDocument/uri")
                    .and_then(Value::as_str)
                    .and_then(|uri| crate::platform::uri_path(uri).ok())
                {
                    if let Some(runtime) = model.try_lock().ok().and_then(|slot| slot.clone()) {
                        runtime.did_save(&path);
                    }
                }
            }
            "typeql/explorer"
            | "textDocument/hover"
            | "textDocument/completion"
            | "textDocument/definition" => {
                if let Some(id) = id {
                    let key = id.to_string();
                    let mut active = pending.lock().unwrap();
                    if active.contains_key(&key) {
                        reply = Some(error(id, -32600, "Duplicate outstanding request id"));
                    } else {
                        let cancel = Arc::new(AtomicBool::new(false));
                        let snapshot = documents.read().unwrap().clone();
                        let control = Arc::new(Control {
                            id: id.clone(),
                            cancel,
                            reason: AtomicI64::new(0),
                            replied: AtomicBool::new(false),
                        });
                        active.insert(key.clone(), control.clone());
                        let queue = if method == "typeql/explorer" {
                            &explorer_queue
                        } else {
                            &editor_queue
                        };
                        if let Err(id) = queue.submit(Job {
                            id,
                            method: method.into(),
                            params,
                            documents: snapshot,
                            control,
                        }) {
                            active.remove(&key);
                            reply = Some(error(id, -32000, "Too many pending requests"));
                        }
                    }
                }
            }
            _ => {
                if let Some(id) = id {
                    reply = Some(error(id, -32601, format!("method not found: {method}")));
                }
            }
        }
        if let Some(reply) = reply {
            protocol::write_message(&mut *output.lock().unwrap(), &reply)?;
        }
    }
    Ok(if shutdown { 0 } else { 1 })
}
