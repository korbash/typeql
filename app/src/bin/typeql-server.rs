use std::path::Path;
use typeql_lsp::server::{self, BatchPublisher, Config, Result};
use typeql_lsp::workspace::Workspace;

struct Closed;

impl BatchPublisher for Closed {
    fn publish(&self, _: &[String], _: &[u8]) -> (u16, serde_json::Value) {
        (503, serde_json::json!({"status":"unavailable"}))
    }
}

#[tokio::main]
async fn main() {
    if let Err(message) = run().await {
        eprintln!("typeql-server: {message}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let usage = "usage: typeql-server --config FILE [--init|--check|--status]";
    if args == ["--sdk-revision"] {
        println!("{}", Workspace::BUILD_REVISION.unwrap_or_default());
        return Ok(());
    }
    if args == ["--sdk-checksums"] {
        println!("{}", Workspace::BUILD_CHECKSUMS.unwrap_or_default());
        return Ok(());
    }
    if args == ["--help"] {
        println!("{usage}");
        return Ok(());
    }
    let [flag, file, options @ ..] = args.as_slice() else {
        return Err(usage.into());
    };
    if flag != "--config" {
        return Err(usage.into());
    }
    Workspace::verify_executable()?;
    let config = Config::load(Path::new(file))?;
    match options {
        [] => server::serve(config, Closed).await,
        [option] if option == "--init" => server::Journal::initialize(&config).map(drop),
        [option] if option == "--status" => {
            println!("{}", server::status(&config)?);
            Ok(())
        }
        [option] if option == "--check" => server::check(&config),
        _ => Err(usage.into()),
    }
}
