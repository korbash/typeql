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
enum Job {
    Save { method: String, params: Value },
    Request(Request),
}
struct Request {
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
/// JSON-RPC 2.0 request envelope: the method and the id of a request (None
/// for a notification). `Err` carries the Invalid Request reply, or None for a
/// client response, which needs no reply.
fn envelope(message: &Value) -> Result<(&str, Option<Value>), Option<Value>> {
    let Some(object) = message.as_object() else {
        return Err(Some(error(
            Value::Null,
            -32600,
            "Invalid Request: expected an object",
        )));
    };
    let id = object.get("id");
    if id.is_some_and(|id| !(id.is_string() || id.is_number() || id.is_null())) {
        return Err(Some(error(
            Value::Null,
            -32600,
            "Invalid Request: id must be a string, a number or null",
        )));
    }
    match object.get("method") {
        Some(Value::String(method)) => Ok((method, id.cloned())),
        None if id.is_some() && (object.contains_key("result") || object.contains_key("error")) => {
            Err(None)
        }
        _ => Err(Some(error(
            id.cloned().unwrap_or(Value::Null),
            -32600,
            "Invalid Request: method must be a string",
        ))),
    }
}
/// LSP has no batches. Each request of a JSON-RPC batch is rejected in one
/// batch reply; notifications and client responses get no entry.
fn batch_reply(batch: &[Value]) -> Option<Value> {
    if batch.is_empty() {
        return Some(error(Value::Null, -32600, "Invalid Request: empty batch"));
    }
    let replies = batch
        .iter()
        .filter_map(|message| match envelope(message) {
            Ok((_, Some(id))) => Some(error(id, -32600, "Batch requests are not supported")),
            Ok((_, None)) => None,
            Err(reply) => reply,
        })
        .collect::<Vec<_>>();
    (!replies.is_empty()).then_some(Value::Array(replies))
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
fn finish_request(
    output: &Mutex<impl Write>,
    pending: &Pending,
    job: Request,
    result: Result<Value, RequestFailure>,
) -> Result<(), String> {
    let key = job.id.to_string();
    let mut active = pending.lock().unwrap();
    if job.cancel.load(Ordering::Acquire)
        || !active
            .get(&key)
            .is_some_and(|cancel| Arc::ptr_eq(cancel, &job.cancel))
    {
        return Ok(());
    }
    active.remove(&key);
    drop(active);
    let reply = match result {
        Ok(value) => response(job.id, value),
        Err(failure) => request_error(job.id, failure),
    };
    protocol::write_message(&mut *output.lock().unwrap(), &reply)
}
fn record_notification_failure(root: &Path, method: &str, failure: RequestFailure) {
    crate::journal::event(
        root,
        "lsp.notification.failed",
        json!({"method":method,"reason":failure.reason,"message":failure.message}),
    );
    eprintln!("typeql: {method}: {failure}");
}
fn record_saved(
    root: &Path,
    runtime: &ModelBuilder,
    method: &str,
    params: &Value,
) -> Result<Option<Value>, RequestFailure> {
    let acknowledgement = if method == "textDocument/didSave" {
        let uri = params["textDocument"]["uri"]
            .as_str()
            .ok_or_else(|| RequestFailure::invalid("Missing document URI"))?;
        let path = crate::platform::uri_path(uri).map_err(RequestFailure::invalid)?;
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
                Err(error) => {
                    record_notification_failure(&root, method, RequestFailure::invalid(error))
                }
            }
        }
        runtime.did_change_files(paths)?;
        None
    };
    Ok(acknowledgement)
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
    sender: Option<mpsc::Sender<Job>>,
    dispatch: Option<std::thread::JoinHandle<()>>,
    evaluate: Option<std::thread::JoinHandle<()>>,
    pending: Pending,
}
impl Drop for Queue {
    fn drop(&mut self) {
        for cancel in self.pending.lock().unwrap().values() {
            cancel.store(true, Ordering::Release);
        }
        self.sender.take();
        for thread in [self.dispatch.take(), self.evaluate.take()]
            .into_iter()
            .flatten()
        {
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
    let (send, receive) = mpsc::channel::<Job>();
    let (evaluate, admitted) = mpsc::channel::<Request>();
    let dispatch_root = root.clone();
    let dispatch_output = output.clone();
    let dispatch_pending = pending.clone();
    let dispatch_model = model.clone();
    let dispatch = std::thread::spawn(move || {
        // Admit semantic requests in input order after recording preceding saves.
        // Recording a later save must remain possible during an active rebuild.
        while let Ok(job) = receive.recv() {
            match job {
                Job::Save { method, params } => {
                    let result = crate::saved::catch_request_panic("LSP notification", || {
                        let runtime = ModelBuilder::shared(Workspace::load(&dispatch_root)?)?;
                        let result = record_saved(&dispatch_root, &runtime, &method, &params)?;
                        *dispatch_model.lock().unwrap() = Some(runtime);
                        Ok(result)
                    })
                    .and_then(|answer| answer);
                    match result {
                        Ok(Some(acknowledgement)) => {
                            if protocol::write_message(
                                &mut *dispatch_output.lock().unwrap(),
                                &acknowledgement,
                            )
                            .is_err()
                            {
                                break;
                            }
                        }
                        Ok(None) => {}
                        Err(failure) => {
                            record_notification_failure(&dispatch_root, &method, failure)
                        }
                    }
                }
                Job::Request(job) if job.method == "typeql/rebuildReport" => {
                    if job.cancel.load(Ordering::Acquire) {
                        continue;
                    }
                    let result = crate::saved::catch_request_panic("LSP request", || {
                        let runtime = ModelBuilder::shared(Workspace::load(&dispatch_root)?)?;
                        *dispatch_model.lock().unwrap() = Some(runtime.clone());
                        Ok(runtime.report()?)
                    })
                    .and_then(|answer| answer);
                    if finish_request(&dispatch_output, &dispatch_pending, job, result).is_err() {
                        break;
                    }
                }
                Job::Request(job) => {
                    if evaluate.send(job).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let job_root = root.clone();
    let job_output = output.clone();
    let job_pending = pending.clone();
    let job_model = model.clone();
    let evaluate = std::thread::spawn(move || {
        let mut worker = Worker::default();
        worker.configure_editor_policy();
        while let Ok(job) = admitted.recv() {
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
            if finish_request(&job_output, &job_pending, job, result).is_err() {
                break;
            }
        }
    });
    let queue = Queue {
        sender: Some(send),
        dispatch: Some(dispatch),
        evaluate: Some(evaluate),
        pending: pending.clone(),
    };
    let mut shutdown = false;
    while let Some(incoming) = protocol::read_incoming(input)? {
        let message = match incoming {
            protocol::Incoming::Message(Value::Array(batch)) => {
                if let Some(reply) = batch_reply(&batch) {
                    protocol::write_message(&mut *output.lock().unwrap(), &reply)?;
                }
                continue;
            }
            protocol::Incoming::Message(message) => message,
            protocol::Incoming::Malformed(failure) => {
                protocol::write_message(
                    &mut *output.lock().unwrap(),
                    &error(Value::Null, -32700, format!("Parse error: {failure}")),
                )?;
                continue;
            }
        };
        let (method, id) = match envelope(&message) {
            Ok(envelope) => envelope,
            Err(reply) => {
                if let Some(reply) = reply {
                    protocol::write_message(&mut *output.lock().unwrap(), &reply)?;
                }
                continue;
            }
        };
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
                if queue
                    .sender
                    .as_ref()
                    .unwrap()
                    .send(Job::Save {
                        method: method.into(),
                        params,
                    })
                    .is_err()
                {
                    record_notification_failure(
                        &root,
                        method,
                        "LSP request worker is unavailable".into(),
                    );
                }
            }
            "typeql/rebuildReport"
            | "textDocument/hover"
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
                        } else if active.len() >= 256 {
                            reply = Some(error(id, -32000, "Too many pending requests"));
                        } else {
                            active.insert(key.clone(), cancel.clone());
                            if queue
                                .sender
                                .as_ref()
                                .unwrap()
                                .send(Job::Request(Request {
                                    id: id.clone(),
                                    method: method.into(),
                                    params,
                                    cancel,
                                }))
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

#[cfg(all(test, unix))]
#[test]
fn saved_notification_and_report_preserve_order_without_blocking_lsp_reader() {
    use std::{io::BufReader, os::unix::net::UnixStream, time::Duration};

    let fixture = crate::model_builder::tests::Fixture::new();
    fixture.model.register_owner();
    let (mut client, server) = UnixStream::pair().unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut replies = BufReader::new(client.try_clone().unwrap());
    let root = fixture.root.clone();
    let serving = std::thread::spawn(move || {
        let mut messages = BufReader::new(server.try_clone().unwrap());
        serve_inner(root, &mut messages, server, None).unwrap()
    });
    let path = fixture.root.join("watched.txt");
    std::fs::write(&path, "saved").unwrap();
    let uri = crate::platform::file_uri(&path);
    let first = fixture.model.with_status_lock(|| {
        for message in [
            json!({"jsonrpc":"2.0","method":"textDocument/didSave","params":{"textDocument":{"uri":uri}}}),
            json!({"jsonrpc":"2.0","method":"typeql/rebuildReport","id":1}),
            json!({"jsonrpc":"2.0","method":"initialize","id":2}),
        ] {
            protocol::write_message(&mut client, &message).unwrap();
        }
        protocol::read_message(&mut replies)
    });
    assert_eq!(first.unwrap().unwrap()["id"], 2);
    let saved = protocol::read_message(&mut replies).unwrap().unwrap();
    assert_eq!(saved["method"], "typeql/saved");
    assert_eq!(saved["params"]["uri"], uri);
    let report = protocol::read_message(&mut replies).unwrap().unwrap();
    assert_eq!(report["id"], 1);
    assert!(report["result"]["pending"][crate::platform::normalized(&path)].is_string());
    assert_eq!(report["result"]["revision"], 0);
    let _ = client.shutdown(std::net::Shutdown::Write);
    serving.join().unwrap();
}

#[cfg(all(test, unix))]
#[test]
fn malformed_json_rpc_gets_spec_replies_and_the_server_continues() {
    use std::{io::BufReader, os::unix::net::UnixStream, time::Duration};

    let fixture = crate::model_builder::tests::Fixture::new();
    let (mut client, server) = UnixStream::pair().unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let mut replies = BufReader::new(client.try_clone().unwrap());
    let root = fixture.root.clone();
    let serving = std::thread::spawn(move || {
        let mut messages = BufReader::new(server.try_clone().unwrap());
        serve_inner(root, &mut messages, server, None).unwrap()
    });
    let truncated = br#"{"jsonrpc":"2.0","id":99,"method":"#;
    let mut frames = format!("Content-Length: {}\r\n\r\n", truncated.len()).into_bytes();
    frames.extend_from_slice(truncated);
    frames.extend_from_slice(b"Content-Length: abc\r\n\r\n");
    client.write_all(&frames).unwrap();
    for message in [
        json!([
            {"jsonrpc":"2.0","id":5,"method":"shutdown"},
            {"jsonrpc":"2.0","method":"initialized"},
            3
        ]),
        json!([{"jsonrpc":"2.0","method":"initialized"}]),
        json!([]),
        json!({"jsonrpc":"2.0","id":{"x":1},"method":"initialize"}),
        json!({"jsonrpc":"2.0","id":[1],"method":"initialize"}),
        json!({"jsonrpc":"2.0","id":8,"method":7}),
        json!(17),
        json!({"jsonrpc":"2.0","id":9,"result":null}),
        json!({"jsonrpc":"2.0","id":"last","method":"shutdown"}),
    ] {
        protocol::write_message(&mut client, &message).unwrap();
    }
    let expected = [
        json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error: EOF while parsing a value at line 1 column 34"}}),
        json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error: invalid Content-Length header \"abc\""}}),
        json!([
            {"jsonrpc":"2.0","id":5,"error":{"code":-32600,"message":"Batch requests are not supported"}},
            {"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid Request: expected an object"}}
        ]),
        json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid Request: empty batch"}}),
        json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid Request: id must be a string, a number or null"}}),
        json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid Request: id must be a string, a number or null"}}),
        json!({"jsonrpc":"2.0","id":8,"error":{"code":-32600,"message":"Invalid Request: method must be a string"}}),
        json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid Request: expected an object"}}),
        json!({"jsonrpc":"2.0","id":"last","result":null}),
    ];
    for expected in expected {
        assert_eq!(
            protocol::read_message(&mut replies).unwrap().unwrap(),
            expected
        );
    }
    let _ = client.shutdown(std::net::Shutdown::Write);
    assert_eq!(serving.join().unwrap(), 0);
}
