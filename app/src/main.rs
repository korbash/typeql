use std::env;
use std::io;
use std::path::PathBuf;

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
    typeql_lsp::lsp::serve(project_root()?, &mut io::stdin().lock(), io::stdout())
}

#[global_allocator]
static ALLOCATOR: typeql_core::Allocator = typeql_core::Allocator;

fn main() {
    let arguments: Vec<String> = env::args().collect();
    if arguments
        .get(1)
        .is_some_and(|argument| argument == "--sdk-revision")
    {
        println!(
            "{}",
            typeql_lsp::workspace::Workspace::BUILD_REVISION.unwrap_or_default()
        );
        return;
    }
    if arguments
        .get(1)
        .is_some_and(|argument| argument == "--sdk-checksums")
    {
        println!(
            "{}",
            typeql_lsp::workspace::Workspace::BUILD_CHECKSUMS.unwrap_or_default()
        );
        return;
    }
    if let Err(error) = typeql_lsp::workspace::Workspace::verify_executable() {
        eprintln!("{error}");
        std::process::exit(1);
    }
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
    if arguments.get(1).map(String::as_str) == Some("--explorer-client") {
        match typeql_lsp::workspace::Workspace::discover().and_then(typeql_lsp::web::run_client) {
            Ok(code) => std::process::exit(code),
            Err(error) => {
                eprintln!("typeql Explorer: {error}");
                std::process::exit(1)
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
    if !arguments
        .get(1)
        .is_some_and(|a| matches!(a.as_str(), "--help" | "--version"))
    {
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
        println!("typeql rebuild|check|sql|inspect|preview|schema|refresh|{}|fixtures|test|doctor [ARGS]\ntypeql lock [--check] | owner stop\ntypeql --run SCRIPT [ARGS] | --stdio | --web | --web-start | --web-stop", typeql_lsp::cli::DATA_TESTS_COMMAND);
        println!("{}", typeql_lsp::cli::REFRESH_USAGE);
        println!("{}", typeql_lsp::cli::DATA_TESTS_USAGE);
        println!("{}", typeql_lsp::cli::SQL_USAGE);
        println!("typeql schema reports each table's declared max_lag in seconds when known.");
        return;
    }
    if matches!(&arguments[1..], [cmd, flag] if cmd == typeql_lsp::cli::DATA_TESTS_COMMAND && flag == "--help")
    {
        println!("{}", typeql_lsp::cli::DATA_TESTS_USAGE);
        println!("  --batch    Print checks and jobs. Add --sql ID for one exact violation query.");
        println!("  --run      Run the adapter and save the manifest with the completed run.");
        println!("  --report   Recheck a completed run against the current model and scope.");
        println!("  --scope    JSON file with connection, role and policy identifiers.");
        println!(
            "  --slice    Current data version. Without a known match use --max-age (15m, 2h)."
        );
        println!("  ADDRESS    Filter test IDs by substring.");
        println!("  --sql     Print queries for violating rows instead of the JSON list.");
        return;
    }
    if matches!(&arguments[1..], [cmd, flag] if cmd == "refresh" && flag == "--help") {
        println!("{}", typeql_lsp::cli::REFRESH_USAGE);
        println!("  --dialect  Use sqlite (default) or snowflake for planning, execution and verification.");
        println!("  --plan     Show a JSON plan without writing. Add --run and --scope to discover input versions.");
        println!("  --run      Start the consumer adapter. Apply the plan unless a read-only mode is selected.");
        println!(
            "  --recover PLAN_ID   Read the original plan and receipt without executing it again."
        );
        println!("  --verify-release [--expect ID]   Check all managed tables without writing.");
        println!("  --scope    JSON file with connection, role and policy identifiers.");
        println!("  --full     Recalculate a derived table in full for this invocation.");
        println!("  --reset    Start a new source generation and preserve accepted history.");
        return;
    }
    if matches!(&arguments[1..], [cmd, flag] if cmd == "sql" && flag == "--help") {
        println!("{}", typeql_lsp::cli::SQL_USAGE);
        println!(
            "  --statistics    Recheck saved measurements with the current --scope JSON file."
        );
        println!("  --slice         Current data version. Without a known match use --max-age (15m, 2h).");
        println!("  --explain-cost  Enable cost planning and show the search report.");
        println!("  --budget-ms     Enable cost planning with a search budget (default 5000 ms).");
        println!("  --max-lag       Maximum data lag in minutes or hours (e.g. 15m, 2h, 0m).");
        return;
    }
    if !arguments
        .get(1)
        .is_some_and(|a| matches!(a.as_str(), "lock"))
    {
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
        "fixtures",
        "test",
        "doctor",
        "lock",
        "refresh",
        typeql_lsp::cli::DATA_TESTS_COMMAND,
    ];
    let result = if arguments.get(1).map(String::as_str) == Some("owner")
        && arguments.get(2).map(String::as_str) == Some("stop")
    {
        typeql_lsp::workspace::Workspace::discover()
            .and_then(|workspace| {
                typeql_lsp::workspace_owner::stop(&workspace)?;
                typeql_lsp::web::wait_for_stop(&workspace.root)
            })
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
    } else if arguments.get(1).map(String::as_str) == Some("--web-stop") {
        project_root().and_then(|root| typeql_lsp::web::stop(&root))
    } else if arguments.get(1).map(String::as_str) == Some("--web-start") {
        project_root()
            .and_then(|root| typeql_lsp::web::start(&root))
            .map(|explorer| {
                println!("{}", serde_json::json!({"url":explorer.browser_url(),"origin":explorer.url,"directory":explorer.directory,"access_token":explorer.access_token}));
                0
            })
    } else if arguments.get(1).is_none() || arguments.get(1).map(String::as_str) == Some("--stdio")
    {
        run_stdio()
    } else {
        Err("usage: typeql [--stdio] | --run SCRIPT [ARGS] | --web | --web-start | --web-stop".to_string())
    };
    match result {
        Ok(status) => std::process::exit(status),
        Err(failure) => {
            eprintln!("typeql-lsp: {failure}");
            std::process::exit(1);
        }
    }
}
