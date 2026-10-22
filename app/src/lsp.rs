//! Protocol handling stays responsive while the two semantic workers evaluate.
use crate::{
    live,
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
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, RwLock,
    },
};

type Pending = Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>;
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
    cancel: Arc<AtomicBool>,
}
struct Queue {
    sender: Option<mpsc::SyncSender<Job>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Queue {
    fn start<W: Write + Send + 'static>(
        root: PathBuf,
        output: Arc<Mutex<W>>,
        pending: Pending,
        explorer: Arc<RwLock<Option<Explorer>>>,
    ) -> Self {
        // Bound outstanding work even if a client sends requests faster than Lua.
        let (sender, receiver) = mpsc::sync_channel::<Job>(64);
        let thread = std::thread::spawn(move || {
            // This stable thread also spawns the process (Linux PDEATHSIG owner).
            let mut worker = Worker::default();
            worker.restrict_user_code();
            for job in receiver {
                worker.set_cancellation(job.cancel.clone());
                let result = if job.cancel.load(Ordering::Acquire) {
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
                let message = if job.cancel.load(Ordering::Acquire) {
                    error(job.id.clone(), -32800, "Request cancelled")
                } else {
                    match result {
                        Ok(value) => response(job.id.clone(), value),
                        Err(failure) => error(job.id.clone(), -32603, failure),
                    }
                };
                let sent = protocol::write_message(&mut *output.lock().unwrap(), &message);
                active.remove(&job.id.to_string());
                if sent.is_err() {
                    break;
                }
            }
        });
        Self {
            sender: Some(sender),
            thread: Some(thread),
        }
    }
    fn submit(&self, job: Job) -> Result<(), Value> {
        self.sender
            .as_ref()
            .unwrap()
            .try_send(job)
            .map_err(|e| match e {
                mpsc::TrySendError::Full(job) | mpsc::TrySendError::Disconnected(job) => job.id,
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
            cancel.store(true, Ordering::Release);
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
    );
    let explorer_queue = Queue::start(
        root.clone(),
        output.clone(),
        pending.clone(),
        explorer.clone(),
    );
    // Drop before queues on every exit path, including malformed input/EOF.
    let _cancellation = CancelAll(pending.clone());
    let mut shutdown = false;
    let mut explorer_started = false;
    while let Some(message) = protocol::read_message(input)? {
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
                if let Some(id) = id {
                    reply = Some(response(
                        id,
                        json!({
                            "capabilities":{"completionProvider":{"triggerCharacters":[".",":"]},"hoverProvider":true,"definitionProvider":true,"textDocumentSync":1},
                            "serverInfo":{"name":"typeql-lsp","version":env!("CARGO_PKG_VERSION")}
                        }),
                    ));
                }
            }
            "initialized" if !shutdown && !explorer_started => {
                explorer_started = true;
                let root = root.clone();
                let target = explorer.clone();
                std::thread::spawn(move || {
                    *target.write().unwrap() = start_explorer(&root);
                });
            }
            "$/cancelRequest" => {
                if let Some(id) = params.get("id") {
                    if let Some(flag) = pending.lock().unwrap().get(&id.to_string()) {
                        flag.store(true, Ordering::Release);
                    }
                }
            }
            "shutdown" => {
                shutdown = true;
                for flag in pending.lock().unwrap().values() {
                    flag.store(true, Ordering::Release);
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
                    documents.write().unwrap().remove(uri);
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
                        active.insert(key.clone(), cancel.clone());
                        let queue = if method == "typeql/explorer" {
                            &explorer_queue
                        } else {
                            &editor_queue
                        };
                        if let Err(id) = queue.submit(Job {
                            id,
                            method: method.into(),
                            params,
                            documents: documents.read().unwrap().clone(),
                            cancel,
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
