//! LSP transport and cancellation; the owner builds the shared saved model.
use crate::{
    model_builder::ModelBuilder,
    protocol::{self, Explorer},
    requests, syntax,
    worker::{Worker, REQUEST_CANCELLED},
    workspace::Workspace,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{BufRead, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
};
struct Job {
    id: Value,
    method: String,
    params: Value,
    cancel: Arc<AtomicBool>,
}
type Pending = Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>;
fn response(id: Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":result})
}
fn error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message.into()}})
}
fn configured_explorer(root: &Path) -> Option<Explorer> {
    Some(Explorer {
        url: std::env::var("TYPEQL_EXPLORER_URL")
            .ok()
            .filter(|s| !s.is_empty())?,
        access_token: std::env::var("TYPEQL_EXPLORER_TOKEN").ok(),
        directory: std::env::var("TYPEQL_PREVIEW_DIR")
            .unwrap_or_else(|_| root.join(".typeql/previews").to_string_lossy().into_owned()),
    })
}
struct Queue {
    sender: Option<mpsc::SyncSender<Job>>,
    thread: Option<std::thread::JoinHandle<()>>,
    pending: Pending,
}
impl Drop for Queue {
    fn drop(&mut self) {
        for cancel in self.pending.lock().unwrap().values() {
            cancel.store(true, Ordering::Release);
        }
        self.sender.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
pub fn serve<W: Write + Send + 'static>(
    root: PathBuf,
    input: &mut impl BufRead,
    output: W,
) -> Result<i32, String> {
    serve_with_failure_handler(root, input, output, None)
}
pub fn serve_with_failure_handler<W: Write + Send + 'static>(
    root: PathBuf,
    input: &mut impl BufRead,
    output: W,
    _fatal: Option<Arc<dyn Fn(&str) + Send + Sync>>,
) -> Result<i32, String> {
    let output = Arc::new(Mutex::new(output));
    let pending: Pending = Default::default();
    let model: Arc<Mutex<Option<Arc<ModelBuilder>>>> = Default::default();
    let (send, receive) = mpsc::sync_channel::<Job>(256);
    let job_root = root.clone();
    let job_output = output.clone();
    let job_pending = pending.clone();
    let job_model = model.clone();
    let thread = std::thread::spawn(move || {
        let mut worker = Worker::default();
        worker.configure_editor_policy();
        while let Ok(job) = receive.recv() {
            if job.cancel.load(Ordering::Acquire) {
                continue;
            }
            worker.set_cancellation(job.cancel.clone());
            let result = (|| {
                let runtime = ModelBuilder::shared(Workspace::load(&job_root)?)?;
                *job_model.lock().unwrap() = Some(runtime.clone());
                worker.attach(runtime.clone());
                match job.method.as_str() {
                    "typeql/rebuild" | "workspace/executeCommand" => {
                        runtime.rebuild(|| job.cancel.load(Ordering::Acquire))
                    }
                    "typeql/inspect" => {
                        let target = serde_json::from_value(job.params.clone())
                            .map_err(|error| error.to_string())?;
                        runtime
                            .execute_saved(crate::saved::SavedRequest::Inspect(target), || {
                                job.cancel.load(Ordering::Acquire)
                            })?
                            .wire()
                    }
                    "typeql/explorer" => {
                        requests::evaluate_explorer(&mut worker, &job_root, &job.params)
                    }
                    "textDocument/diagnostic" => {
                        use sha2::{Digest, Sha256};
                        let diagnostic =
                            requests::diagnostic_report(&mut worker, &job_root, &job.params)?;
                        let items = diagnostic.items;
                        let (revision, source_hash) =
                            diagnostic.source.map_or((None, None), |source| {
                                (Some(source.revision), source.source_hash)
                            });
                        let result_id = format!(
                            "{:x}",
                            Sha256::digest(
                                json!([
                                    job.params["textDocument"]["uri"],
                                    revision,
                                    source_hash,
                                    items
                                ])
                                .to_string()
                                .as_bytes()
                            )
                        );
                        Ok(if job.params["previousResultId"] == result_id {
                            json!({"kind":"unchanged","resultId":result_id})
                        } else {
                            json!({"kind":"full","resultId":result_id,"items":items})
                        })
                    }
                    "textDocument/documentSymbol" | "textDocument/semanticTokens/full" => {
                        runtime.wait(|| job.cancel.load(Ordering::Acquire))?;
                        let uri = job.params["textDocument"]["uri"]
                            .as_str()
                            .ok_or("Missing document URI")?;
                        let source = std::fs::read_to_string(crate::platform::uri_path(uri)?)
                            .map_err(|e| e.to_string())?;
                        if job.method == "textDocument/documentSymbol" {
                            syntax::document_symbols(&source)
                        } else {
                            syntax::semantic_tokens(&source)
                        }
                    }
                    method => {
                        let (uri, position) = requests::editor_position(&job.params)?;
                        let operation = crate::saved::EditorOperation::parse(
                            method.strip_prefix("textDocument/").unwrap_or(method),
                        )
                        .ok_or("Unknown editor operation")?;
                        requests::evaluate_request(
                            &mut worker,
                            &job_root,
                            operation,
                            uri,
                            position,
                            configured_explorer(&job_root).as_ref(),
                        )
                    }
                }
            })();
            let key = job.id.to_string();
            let active = job_pending.lock().unwrap().remove(&key);
            if active.is_none() || job.cancel.load(Ordering::Acquire) {
                continue;
            }
            let reply = match result {
                Ok(value) => response(job.id, value),
                Err(reason) => error(
                    job.id,
                    if reason == REQUEST_CANCELLED {
                        -32800
                    } else if reason.starts_with("position ")
                        || reason.contains("request does not contain")
                    {
                        -32602
                    } else {
                        -32603
                    },
                    reason,
                ),
            };
            if protocol::write_message(&mut *job_output.lock().unwrap(), &reply).is_err() {
                break;
            }
        }
    });
    let queue = Queue {
        sender: Some(send),
        thread: Some(thread),
        pending: pending.clone(),
    };
    let mut shutdown = false;
    while let Some(message) = protocol::read_message(input)? {
        let Some(method) = message["method"].as_str() else {
            continue;
        };
        let id = message.get("id").cloned();
        let params = message
            .get("params")
            .cloned()
            .filter(|v| !v.is_null())
            .unwrap_or_else(|| json!({}));
        if !params.is_object() {
            if let Some(id) = id {
                protocol::write_message(
                    &mut *output.lock().unwrap(),
                    &error(id, -32602, "Expected object parameters"),
                )?;
            }
            continue;
        }
        let mut reply = None;
        match method {
            "initialize" => {
                if let Some(id) = id {
                    reply = Some(response(
                        id,
                        json!({"capabilities":{"completionProvider":{"triggerCharacters":[".",":"]},"hoverProvider":true,"definitionProvider":true,"documentSymbolProvider":true,"semanticTokensProvider":{"legend":{"tokenTypes":["namespace","type","function","variable","parameter","property","keyword","string","number","comment","operator"],"tokenModifiers":[]},"full":true},"textDocumentSync":{"openClose":false,"change":0,"save":true},"diagnosticProvider":{"identifier":"typeql","interFileDependencies":true,"workspaceDiagnostics":false},"executeCommandProvider":{"commands":["typeql.rebuild"]},"workspace":{"fileOperations":{"didCreate":{"filters":[{"pattern":{"glob":"**/*.lua"}}]},"didDelete":{"filters":[{"pattern":{"glob":"**/*.lua"}}]},"didRename":{"filters":[{"pattern":{"glob":"**/*.lua"}}]}}}},"serverInfo":{"name":"typeql-lsp","version":env!("CARGO_PKG_VERSION")}}),
                    ));
                }
            }
            "initialized"
            | "textDocument/didOpen"
            | "textDocument/didChange"
            | "textDocument/didClose" => {}
            "$/cancelRequest" => {
                if let Some(cancel) = pending.lock().unwrap().remove(&params["id"].to_string()) {
                    cancel.store(true, Ordering::Release);
                    if let Some(model) = model.lock().unwrap().as_ref() {
                        model.interrupt();
                    }
                    reply = Some(error(params["id"].clone(), -32800, "Request cancelled"));
                }
            }
            "shutdown" => {
                shutdown = true;
                for cancel in pending.lock().unwrap().values() {
                    cancel.store(true, Ordering::Release);
                }
                if let Some(model) = model.lock().unwrap().as_ref() {
                    model.interrupt();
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
            "textDocument/didSave" => {
                if let Some(uri) = params["textDocument"]["uri"].as_str() {
                    let runtime = ModelBuilder::shared(Workspace::load(&root)?)?;
                    *model.lock().unwrap() = Some(runtime.clone());
                    runtime.did_save(&crate::platform::uri_path(uri)?);
                    protocol::write_message(
                        &mut *output.lock().unwrap(),
                        &json!({"jsonrpc":"2.0","method":"typeql/saved","params":{"uri":uri}}),
                    )?;
                }
            }
            "workspace/didCreateFiles"
            | "workspace/didDeleteFiles"
            | "workspace/didRenameFiles"
            | "workspace/didChangeWatchedFiles" => {
                let runtime = ModelBuilder::shared(Workspace::load(&root)?)?;
                let entries = params["files"].as_array().or(params["changes"].as_array());
                let paths = entries
                    .into_iter()
                    .flatten()
                    .flat_map(|entry| [&entry["uri"], &entry["oldUri"], &entry["newUri"]])
                    .filter_map(Value::as_str)
                    .filter_map(|uri| crate::platform::uri_path(uri).ok())
                    .filter(|path| path.starts_with(&root))
                    .collect();
                runtime.did_change_files(paths);
                *model.lock().unwrap() = Some(runtime);
            }
            "typeql/rebuildReport" => {
                if let Some(id) = id {
                    let runtime = ModelBuilder::shared(Workspace::load(&root)?)?;
                    reply = Some(response(id, runtime.report()?));
                    *model.lock().unwrap() = Some(runtime);
                }
            }
            "textDocument/hover"
            | "textDocument/completion"
            | "textDocument/definition"
            | "textDocument/diagnostic"
            | "textDocument/documentSymbol"
            | "textDocument/semanticTokens/full"
            | "typeql/explorer"
            | "typeql/rebuild"
            | "typeql/inspect"
            | "workspace/executeCommand" => {
                if let Some(id) = id {
                    if method == "workspace/executeCommand" && params["command"] != "typeql.rebuild"
                    {
                        reply = Some(error(id, -32602, "Unknown command"));
                    } else {
                        let key = id.to_string();
                        let cancel = Arc::new(AtomicBool::new(false));
                        let mut active = pending.lock().unwrap();
                        if active.contains_key(&key) {
                            reply = Some(error(id, -32600, "Duplicate outstanding request id"));
                        } else {
                            active.insert(key.clone(), cancel.clone());
                            if queue
                                .sender
                                .as_ref()
                                .unwrap()
                                .try_send(Job {
                                    id: id.clone(),
                                    method: method.into(),
                                    params,
                                    cancel,
                                })
                                .is_err()
                            {
                                active.remove(&key);
                                reply = Some(error(id, -32000, "Too many pending requests"));
                            }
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
