use serde::Deserialize;
use std::env;
use std::io::{self, Read};
use std::path::PathBuf;
use typeql_lsp::syntax::{self, Position};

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
    let mut command = std::process::Command::new(typeql_lsp::platform::worker_binary()?);
    workspace.configure(&mut command);
    let cwd = env::current_dir().map_err(|e| e.to_string())?;
    command
        .current_dir(&cwd)
        .env("PWD", typeql_lsp::platform::normalized(&cwd));
    command.arg("worker").arg("--run").args(arguments);
    let status = typeql_lsp::worker::run_remote(&workspace, &mut command)?;
    Ok(status.code().unwrap_or(1))
}

fn run_stdio() -> Result<i32, String> {
    typeql_lsp::lsp::serve_with_failure_handler(
        project_root()?,
        &mut io::stdin().lock(),
        io::stdout(),
        Some(std::sync::Arc::new(|reason| {
            eprintln!("typeql-lsp: {reason}");
            std::process::exit(1);
        })),
    )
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

#[global_allocator]
static ALLOCATOR: typeql_core::Allocator = typeql_core::Allocator;

fn main() {
    let arguments: Vec<String> = env::args().collect();
    // Worker invocations already belong to their parent's selected SDK.
    if arguments.get(1).map(String::as_str) == Some("worker") {
        let result = typeql_lsp::lua_worker::run(&arguments[2..]);
        match result {
            Ok(code) => std::process::exit(code),
            Err(error) => {
                eprintln!("typeql worker: {error}");
                std::process::exit(1);
            }
        }
    }
    if arguments.get(1).map(String::as_str) == Some("--check-lua") {
        match typeql_lsp::lua_worker::check_files(&arguments[2..]) {
            Ok(code) => std::process::exit(code),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
    }
    if arguments.get(1).map(String::as_str) == Some("--workspace-owner") {
        let result =
            typeql_lsp::workspace::Workspace::discover().and_then(typeql_lsp::workspace_owner::run);
        match result {
            Ok(code) => std::process::exit(code),
            Err(error) => {
                eprintln!("typeql owner: {error}");
                std::process::exit(1);
            }
        }
    }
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
    if arguments.get(1).map(String::as_str) == Some("--engine-hash") {
        println!("{}", typeql_core::ENGINE_HASH);
        return;
    }
    if arguments.get(1).is_some_and(|a| a == "--version") {
        println!("typeql {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if arguments.get(1).is_some_and(|a| a == "--help") {
        println!("typeql rebuild|check|sql|inspect|preview|schema|schema-check|benchmark|fixtures|test|doctor [ARGS]\ntypeql lock [--check] | owner stop\ntypeql --run SCRIPT [ARGS] | --stdio | --web | --web-start");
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
        "rebuild",
        "check",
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
    let result = if arguments.get(1).map(String::as_str) == Some("owner")
        && arguments.get(2).map(String::as_str) == Some("stop")
    {
        typeql_lsp::workspace::Workspace::discover()
            .and_then(|workspace| typeql_lsp::workspace_owner::stop(&workspace))
            .map(|_| 0)
    } else if arguments
        .get(1)
        .is_some_and(|s| commands.contains(&s.as_str()))
    {
        typeql_lsp::cli::run(&arguments[1], &arguments[2..])
    } else if arguments.get(1).map(String::as_str) == Some("--run") {
        run_lua(&arguments[2..])
    } else if arguments.get(1).map(String::as_str) == Some("--web") {
        project_root().and_then(|root| typeql_lsp::web::run(&root))
    } else if arguments.get(1).map(String::as_str) == Some("--web-start") {
        project_root()
            .and_then(|root| typeql_lsp::web::start(&root))
            .map(|explorer| {
                println!("{}", serde_json::json!({"url":explorer.browser_url(),"origin":explorer.url,"directory":explorer.directory,"access_token":explorer.access_token}));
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
                serde_json::json!({"scopes":syntax::lexical_scopes(&source)?,"offsets":syntax::probe_offsets(&source)?,"module_offsets":syntax::module_probe_offsets(&source)?,"functions":syntax::callable_bindings(&source)?})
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
