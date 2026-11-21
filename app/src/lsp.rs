//! LSP transport and cancellation; the owner builds the shared saved model.
use crate::{
    model_builder::ModelBuilder,
    protocol::{self, Explorer},
    requests,
    saved::{FailureReason, RequestFailure},
    syntax,
    worker::Worker,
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
fn request_error(id: Value, failure: RequestFailure) -> Value {
    let code = match failure.reason {
        FailureReason::Cancelled => -32800,
        FailureReason::InvalidParameters => -32602,
        _ => -32603,
    };
    let mut reply = error(id, code, failure.message);
    if let Some(data) = failure.data {
        reply["error"]["data"] = json!(data);
    }
    reply
}
fn record_notification_failure(root: &Path, method: &str, failure: RequestFailure) {
    crate::journal::event(
        root,
        "lsp.notification.failed",
        json!({"method":method,"reason":failure.reason,"message":failure.message}),
    );
    eprintln!("typeql: {method}: {failure}");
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
    serve_inner(
        root,
        input,
        output,
        #[cfg(test)]
        None,
    )
}
fn serve_inner<W: Write + Send + 'static>(
    root: PathBuf,
    input: &mut impl BufRead,
    output: W,
    #[cfg(test)] panic_job: Option<Value>,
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
            let result = crate::saved::catch_request_panic(
                "LSP request",
                || -> Result<Value, RequestFailure> {
                    let runtime = ModelBuilder::shared(Workspace::load(&job_root)?)?;
                    *job_model.lock().unwrap() = Some(runtime.clone());
                    worker.attach(runtime.clone());
                    #[cfg(test)]
                    if panic_job.as_ref() == Some(&job.id) {
                        panic!("injected LSP job panic");
                    }
                    match job.method.as_str() {
                        "typeql/rebuild" | "workspace/executeCommand" => {
                            runtime.rebuild(|| job.cancel.load(Ordering::Acquire))
                        }
                        "typeql/inspect" => {
                            let target = serde_json::from_value(job.params.clone())
                                .map_err(|error| RequestFailure::invalid(error.to_string()))?;
                            Ok(runtime
                                .execute_saved(crate::saved::SavedRequest::Inspect(target), || {
                                    job.cancel.load(Ordering::Acquire)
                                })?
                                .wire()?)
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
                                Ok(syntax::document_symbols(&source)?)
                            } else {
                                Ok(syntax::semantic_tokens(&source)?)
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
                },
            );
            let result = match result {
                Ok(result) => result,
                Err(error) => {
                    worker = Worker::default();
                    worker.configure_editor_policy();
                    Err(error)
                }
            };
            let key = job.id.to_string();
            let active = job_pending.lock().unwrap().remove(&key);
            if active.is_none() || job.cancel.load(Ordering::Acquire) {
                continue;
            }
            let reply = match result {
                Ok(value) => response(job.id, value),
                Err(failure) => request_error(job.id, failure),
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
            } else {
                record_notification_failure(
                    &root,
                    method,
                    RequestFailure::invalid("Expected object parameters"),
                );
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
            "textDocument/didSave"
            | "workspace/didCreateFiles"
            | "workspace/didDeleteFiles"
            | "workspace/didRenameFiles"
            | "workspace/didChangeWatchedFiles" => {
                let record = || -> Result<Option<Value>, RequestFailure> {
                    let runtime = ModelBuilder::shared(Workspace::load(&root)?)?;
                    let acknowledgement = if method == "textDocument/didSave" {
                        let uri = params["textDocument"]["uri"]
                            .as_str()
                            .ok_or_else(|| RequestFailure::invalid("Missing document URI"))?;
                        let path =
                            crate::platform::uri_path(uri).map_err(RequestFailure::invalid)?;
                        runtime.did_save(&path)?;
                        Some(json!({"jsonrpc":"2.0","method":"typeql/saved","params":{"uri":uri}}))
                    } else {
                        let entries = params["files"]
                            .as_array()
                            .or(params["changes"].as_array())
                            .ok_or_else(|| RequestFailure::invalid("Missing changed file list"))?;
                        let mut paths = Vec::new();
                        for uri in entries
                            .iter()
                            .flat_map(|entry| [&entry["uri"], &entry["oldUri"], &entry["newUri"]])
                            .filter_map(Value::as_str)
                        {
                            match crate::platform::uri_path(uri) {
                                Ok(path) if path.starts_with(&root) => paths.push(path),
                                Ok(_) => (),
                                Err(error) => record_notification_failure(
                                    &root,
                                    method,
                                    RequestFailure::invalid(error),
                                ),
                            }
                        }
                        runtime.did_change_files(paths)?;
                        None
                    };
                    *model.lock().unwrap() = Some(runtime);
                    Ok(acknowledgement)
                };
                match record() {
                    Ok(Some(acknowledgement)) => {
                        protocol::write_message(&mut *output.lock().unwrap(), &acknowledgement)?
                    }
                    Ok(None) => (),
                    Err(failure) => record_notification_failure(&root, method, failure),
                }
            }
            "typeql/rebuildReport" => {
                if let Some(id) = id {
                    let report = (|| {
                        let runtime = ModelBuilder::shared(Workspace::load(&root)?)?;
                        let result = runtime.report()?;
                        *model.lock().unwrap() = Some(runtime);
                        Ok(result)
                    })();
                    reply = Some(match report {
                        Ok(value) => response(id, value),
                        Err(failure) => request_error(id, failure),
                    });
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

#[cfg(all(test, unix))]
#[test]
fn panicking_lsp_job_replies_once_and_the_next_job_runs() {
    use std::{io::BufReader, os::unix::net::UnixStream, time::Duration};

    let fixture = crate::model_builder::tests::Fixture::new();
    fixture.model.register_owner();
    let (mut client, server) = UnixStream::pair().unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let mut replies = BufReader::new(client.try_clone().unwrap());
    let root = fixture.root.clone();
    let serving = std::thread::spawn(move || {
        let mut messages = BufReader::new(server.try_clone().unwrap());
        serve_inner(root, &mut messages, server, Some(json!(1))).unwrap()
    });
    for id in [1, 2] {
        protocol::write_message(
            &mut client,
            &json!({"jsonrpc":"2.0","id":id,"method":"typeql/rebuild"}),
        )
        .unwrap();
    }
    let failed = protocol::read_message(&mut replies).unwrap().unwrap();
    assert_eq!(failed["id"], 1);
    assert_eq!(failed["error"]["code"], -32603);
    assert_eq!(
        failed["error"]["message"],
        "LSP request panicked: injected LSP job panic"
    );
    let rebuilt = protocol::read_message(&mut replies).unwrap().unwrap();
    assert_eq!(rebuilt["id"], 2);
    assert!(rebuilt["result"]["revision"].as_u64().unwrap() > 0);
    let _ = client.shutdown(std::net::Shutdown::Write);
    serving.join().unwrap();
}
