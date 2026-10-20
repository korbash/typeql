use serde::Deserialize;
use serde_json::{json, Value};
use std::env;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use typeql_lsp::syntax::{self, Position};

use typeql_lsp::{
    live,
    protocol::{read_message, write_message, Explorer},
    requests::{evaluate_explorer, evaluate_request, Document},
    web,
    worker::Worker,
};
fn start_explorer(root: &Path) -> Option<Explorer> {
    if env::var("TYPEQL_EXPLORER_AUTOSTART")
        .or_else(|_| env::var("TYPEQL_PREVIEW_AUTOSTART"))
        .as_deref()
        == Ok("0")
    {
        return None;
    }
    match web::start(root) {
        Ok(explorer) => {
            eprintln!("typeql-lsp: Explorer ready at {}", explorer.url);
            Some(explorer)
        }
        Err(error) => {
            eprintln!("typeql-lsp: Explorer unavailable: {error}; run make web-build to prepare the interface");
            None
        }
    }
}

#[derive(Deserialize)]
struct SyntaxInput {
    source: String,
    position: Position,
}

fn project_root() -> Result<PathBuf, String> {
    Ok(typeql_lsp::workspace::Workspace::discover()?.root)
}

fn run_lua(arguments: &[String]) -> Result<i32, String> {
    let workspace = typeql_lsp::workspace::Workspace::discover()?;
    let mut command = std::process::Command::new(typeql_lsp::platform::lua()?);
    workspace.configure(&mut command);
    // --run accepts a script path relative to the caller, including when a
    // descriptor redirects model/runtime state to a nested project.
    let cwd = env::current_dir().map_err(|e| e.to_string())?;
    command
        .current_dir(&cwd)
        .env("PWD", typeql_lsp::platform::normalized(&cwd));
    let status = command
        .arg(workspace.library.join("lua/typeql/runtime/run.lua"))
        .args(arguments)
        .status()
        .map_err(|e| e.to_string())?;
    Ok(status.code().unwrap_or(1))
}

fn response(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error_response(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message.into() }
    })
}

fn run_stdio() -> Result<i32, String> {
    let root = project_root()?;
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    let shared_documents: live::Documents = Default::default();
    let bridge = if env::var("TYPEQL_EDITOR_BRIDGE").as_deref() != Ok("0") {
        Some(live::serve(&root, shared_documents.clone())?)
    } else {
        None
    };
    let mut shutdown_requested = false;
    let mut explorer = None;
    let mut explorer_started = false;
    let mut worker = Worker::default();
    let mut workspace_worker = Worker::default();

    while let Some(message) = read_message(&mut input)? {
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        let id = message.get("id").cloned();
        let mut parameters = message.get("params").cloned().unwrap_or_else(|| json!({}));
        if parameters["editorProvider"].is_null() {
            if let Some(bridge) = &bridge {
                parameters["editorProvider"] = json!(bridge.endpoint);
            }
        }
        let documents = shared_documents.read().unwrap();
        let result = match method {
            "initialize" => id.map(|id| {
                if !explorer_started {
                    explorer = start_explorer(&root);
                    explorer_started = true;
                }
                worker.prepare(&root, explorer.as_ref());
                response(
                    id,
                    json!({
                        "capabilities": {
                            "completionProvider": { "triggerCharacters": [".", ":"] },
                            "hoverProvider": true,
                            "definitionProvider": true,
                            "textDocumentSync": 1,
                        },
                        "serverInfo": { "name": "typeql-lsp", "version": env!("CARGO_PKG_VERSION") },
                    }),
                )
            }),
            // Explorer builds on demand. Warming its separate worker here
            // blocked all editor requests and built the same schema twice.
            "initialized" => None,
            "typeql/explorer" => id.map(|id| {
                match evaluate_explorer(
                    &mut workspace_worker,
                    &root,
                    {
                        let mut packet = parameters.clone();
                        if packet.get("buffers").is_none() {
                            packet["buffers"] = json!(documents
                                .iter()
                                .map(|(uri, d)| json!({"uri":uri,"source":d.text}))
                                .collect::<Vec<_>>());
                        }
                        packet
                    },
                    explorer.as_ref(),
                ) {
                    Ok(value) => response(id, value),
                    Err(failure) => error_response(id, -32603, failure),
                }
            }),
            "shutdown" => {
                shutdown_requested = true;
                id.map(|id| response(id, Value::Null))
            }
            "exit" => return Ok(if shutdown_requested { 0 } else { 1 }),
            "textDocument/didOpen" => {
                drop(documents);
                let mut documents = shared_documents.write().unwrap();
                if let Some(document) = parameters.get("textDocument") {
                    if let (Some(uri), Some(text)) = (
                        document.get("uri").and_then(Value::as_str),
                        document.get("text").and_then(Value::as_str),
                    ) {
                        documents.insert(
                            uri.to_string(),
                            Document {
                                text: text.to_string(),
                                version: document.get("version").and_then(Value::as_i64),
                                probe_offsets: syntax::probe_offsets(text).unwrap_or_default(),
                            },
                        );
                    }
                }
                None
            }
            "textDocument/didChange" => {
                drop(documents);
                let mut documents = shared_documents.write().unwrap();
                if let Some(uri) = parameters
                    .pointer("/textDocument/uri")
                    .and_then(Value::as_str)
                {
                    if let Some(document) = documents.get_mut(uri) {
                        if let Some(text) = parameters
                            .pointer("/contentChanges/0/text")
                            .and_then(Value::as_str)
                        {
                            document.text = text.to_string();
                            document.probe_offsets =
                                syntax::probe_offsets(text).unwrap_or_default();
                            document.version = parameters
                                .pointer("/textDocument/version")
                                .and_then(Value::as_i64);
                        }
                    }
                }
                None
            }
            "textDocument/didClose" => {
                drop(documents);
                let mut documents = shared_documents.write().unwrap();
                if let Some(uri) = parameters
                    .pointer("/textDocument/uri")
                    .and_then(Value::as_str)
                {
                    documents.remove(uri);
                }
                None
            }
            "textDocument/completion" | "textDocument/hover" | "textDocument/definition" => {
                id.map(|id| {
                    let operation = if method.ends_with("completion") {
                        "completion"
                    } else if method.ends_with("definition") {
                        "definition"
                    } else {
                        "hover"
                    };
                    eprintln!("typeql-lsp: {operation} requested");
                    match evaluate_request(
                        &mut worker,
                        &root,
                        &documents,
                        operation,
                        &parameters,
                        explorer.as_ref(),
                    ) {
                        Ok(value) => response(id, value),
                        Err(failure) => {
                            eprintln!("typeql-lsp: {failure}");
                            response(
                                id,
                                if operation == "completion" {
                                    json!({ "isIncomplete": false, "items": [] })
                                } else {
                                    Value::Null
                                },
                            )
                        }
                    }
                })
            }
            _ if id.is_some() => {
                id.map(|id| error_response(id, -32601, format!("method not found: {method}")))
            }
            _ => None,
        };
        if let Some(message) = result {
            write_message(&mut output, &message)?;
        }
    }
    Ok(if shutdown_requested { 0 } else { 1 })
}

fn run_syntax(operation: &str) -> Result<i32, String> {
    let mut input = String::new();
    io::stdin()
        .read_to_string(&mut input)
        .map_err(|failure| failure.to_string())?;
    let request: SyntaxInput =
        serde_json::from_str(&input).map_err(|failure| failure.to_string())?;
    let value = match operation {
        "hover" => serde_json::to_value(syntax::hover(&request.source, request.position)?),
        "completion" => {
            serde_json::to_value(syntax::completion(&request.source, request.position)?)
        }
        _ => return Err(format!("unknown syntax operation: {operation}")),
    }
    .map_err(|failure| failure.to_string())?;
    println!(
        "{}",
        serde_json::to_string(&value).map_err(|failure| failure.to_string())?
    );
    Ok(0)
}

fn main() {
    let arguments: Vec<String> = env::args().collect();
    // Delegate to the SDK explicitly selected by this project.
    if !arguments.get(1).is_some_and(|a| {
        matches!(
            a.as_str(),
            "--scope-index" | "--binding-index" | "--syntax" | "--help" | "--version"
        )
    }) {
        if let Ok(w) = typeql_lsp::workspace::Workspace::discover() {
            let selected = w
                .library
                .join(format!("bin/typeql{}", env::consts::EXE_SUFFIX));
            if selected.is_file()
                && env::current_exe().ok().and_then(|p| p.canonicalize().ok())
                    != selected.canonicalize().ok()
                && env::var_os("TYPEQL_SELECTED_LAUNCHER").is_none()
            {
                let status = std::process::Command::new(&selected)
                    .args(&arguments[1..])
                    .env("TYPEQL_SELECTED_LAUNCHER", &selected)
                    .status();
                match status {
                    Ok(s) => std::process::exit(s.code().unwrap_or(1)),
                    Err(e) => {
                        eprintln!("{e}");
                        std::process::exit(1)
                    }
                }
            }
        }
    }
    if arguments.get(1).is_some_and(|a| a == "--version") {
        println!("typeql {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if arguments.get(1).is_some_and(|a| a == "--help") {
        println!("typeql sql|inspect|preview|schema|schema-check|benchmark|fixtures|test|doctor [ARGS]\ntypeql lock [--check]\ntypeql --run SCRIPT [ARGS] | --stdio | --web | --web-start");
        return;
    }
    if !arguments.get(1).is_some_and(|a| {
        matches!(
            a.as_str(),
            "--syntax" | "--scope-index" | "--binding-index" | "lock"
        )
    }) {
        if let Err(e) = typeql_lsp::workspace::Workspace::discover().and_then(|w| w.verify()) {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
    let commands = [
        "sql",
        "inspect",
        "preview",
        "schema",
        "schema-check",
        "benchmark",
        "fixtures",
        "test",
        "doctor",
        "lock",
    ];
    let result = if arguments
        .get(1)
        .is_some_and(|s| commands.contains(&s.as_str()))
    {
        typeql_lsp::cli::run(&arguments[1], &arguments[2..])
    } else if arguments.get(1).map(String::as_str) == Some("--run") {
        run_lua(&arguments[2..])
    } else if arguments.get(1).map(String::as_str) == Some("--web") {
        project_root().and_then(|root| web::run(&root))
    } else if arguments.get(1).map(String::as_str) == Some("--web-start") {
        project_root()
            .and_then(|root| web::start(&root))
            .map(|explorer| {
                println!("{}", serde_json::to_string(&explorer).unwrap());
                0
            })
    } else if arguments
        .get(1)
        .is_some_and(|a| a == "--scope-index" || a == "--binding-index")
    {
        (|| {
            let path = arguments
                .get(2)
                .ok_or("--scope-index requires a Lua file")?;
            let source = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
            let scopes = if arguments[1] == "--binding-index" {
                serde_json::json!({"scopes":syntax::lexical_scopes(&source)?,"offsets":syntax::probe_offsets(&source)?,"functions":syntax::callable_bindings(&source)?})
            } else {
                serde_json::to_value(syntax::lexical_scopes(&source)?).map_err(|e| e.to_string())?
            };
            println!(
                "{}",
                serde_json::to_string(&scopes).map_err(|e| e.to_string())?
            );
            Ok(0)
        })()
    } else if arguments.get(1).map(String::as_str) == Some("--syntax") {
        arguments
            .get(2)
            .ok_or_else(|| "usage: typeql --syntax hover|completion".to_string())
            .and_then(|operation| run_syntax(operation))
    } else if arguments.get(1).is_none() || arguments.get(1).map(String::as_str) == Some("--stdio")
    {
        run_stdio()
    } else {
        Err(
            "usage: typeql [--stdio] | --run SCRIPT [ARGS] | --web | --web-start | --syntax hover|completion"
                .to_string(),
        )
    };
    match result {
        Ok(status) => std::process::exit(status),
        Err(failure) => {
            eprintln!("typeql-lsp: {failure}");
            std::process::exit(1);
        }
    }
}
