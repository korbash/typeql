use std::path::Path;
use typeql_lsp::server::{self, Config, Result};
use typeql_lsp::workspace::Workspace;
use typeql_protocol::refresh::SchemaProfile;

#[tokio::main]
async fn main() {
    if let Err(message) = run().await {
        eprintln!("typeql-server: {message}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let usage = "usage: typeql-server --config FILE [--init|--check|--status|--attest COMMIT DIRECTORY|--adopt-sqlite FILE|--open-first|--once|--refresh NAMESPACE.NAME|--enqueue-pr NUMBER|--pr-status TICKET|--deploy-once]";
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
    // The Snowflake test profile has its own operator path. Attestation is
    // independent of the profile and the daemon dispatches by profile itself.
    if config.profile == SchemaProfile::Snowflake
        && options.first().is_some_and(|option| option != "--attest")
    {
        let options = options.to_vec();
        return tokio::task::spawn_blocking(move || server::snowflake::command(&config, &options))
            .await
            .map_err(|_| "Snowflake control failed".to_string())?;
    }
    match options {
        [] => server::serve(config.clone(), server::batches::Publisher::new(config)).await,
        [option] if option == "--init" => server::Journal::initialize(&config).map(drop),
        [option] if option == "--status" => {
            println!("{}", server::status(&config)?);
            Ok(())
        }
        [option] if option == "--check" => server::check(&config),
        [option, commit, root] if option == "--attest" => {
            let build = typeql_lsp::release::attest(Path::new(root), commit, &config)?;
            println!(
                "{}",
                serde_json::to_string(&build).map_err(|e| e.to_string())?
            );
            Ok(())
        }
        [option, source] if option == "--adopt-sqlite" => {
            server::adopt::adopt(&config, Path::new(source))
        }
        [option] if option == "--open-first" => {
            let journal = server::Journal::open(&config)?;
            let opened = typeql_lsp::release::Releases {
                config: &config,
                journal: &journal,
                repository: config.repository.as_path(),
            }
            .open_first()?;
            println!(
                "{}",
                serde_json::json!({"release":opened.manifest.release,"commit":opened.build.commit,"slice":opened.slice_id,"run_id":opened.run_id})
            );
            Ok(())
        }
        [option, number] if option == "--enqueue-pr" => {
            let number = number
                .parse::<u64>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or("expected a positive PR number")?;
            println!(
                "{}",
                serde_json::json!({"ticket":server::deploy::enqueue(&config,number)?})
            );
            Ok(())
        }
        [option, ticket] if option == "--pr-status" => {
            let ticket = ticket
                .parse::<i64>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or("expected a positive deployment ticket")?;
            println!(
                "{}",
                serde_json::to_string(&server::deploy::report(&config, ticket)?)
                    .map_err(|e| e.to_string())?
            );
            Ok(())
        }
        [option] if option == "--deploy-once" => {
            println!(
                "{}",
                serde_json::to_string(&server::deploy::once(&config)?).map_err(|e| e.to_string())?
            );
            Ok(())
        }
        [option] if option == "--once" => {
            server::scheduler::once(&config, &typeql_lsp::release::Active)
        }
        [option, target] if option == "--refresh" => {
            let task =
                server::scheduler::run_explicit(&config, target, &typeql_lsp::release::Active)?;
            println!(
                "{}",
                serde_json::to_string(&task).map_err(|e| e.to_string())?
            );
            Ok(())
        }
        _ => Err(usage.into()),
    }
}
