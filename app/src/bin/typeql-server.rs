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
    let usage = "usage: typeql-server --config FILE [--init|--check|--status|--attest COMMIT DIRECTORY|--snowflake-plan COMMIT DIRECTORY [--schemas FILE] [--reuse SLOT]|--snowflake-switch READBACK [--rollback]|--adopt-sqlite FILE|--open-first|--once|--refresh NAMESPACE.NAME|--enqueue-pr NUMBER|--pr-status TICKET|--deploy-once|--stage-pr NUMBER HEAD|--next-release|--first-release BASE|--github-init-pr BASE NUMBER HEAD|--open-first-pr NUMBER HEAD|--github-init SHA|--github-resume SHA]";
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
    if let [op, file, extra @ ..] = options {
        if op == "--snowflake-switch" {
            let reverse = match extra {
                [] => false,
                [flag] if flag == "--rollback" => true,
                _ => return Err(usage.into()),
            };
            let read = std::fs::read(file).map_err(|_| "cannot read owner evidence")?;
            println!(
                "{}",
                server::snowflake::reconcile_views(&config, &read, reverse)?
            );
            return Ok(());
        }
    }
    if let [op, commit, root, extra @ ..] = options {
        if op == "--snowflake-plan" {
            let (extra, prior) = match extra {
                [opts @ .., flag, id] if flag == "--reuse" => (opts, Some(id.clone())),
                _ => (extra, None),
            };
            let schemas = match extra {
                [] => None,
                [flag, file] if flag == "--schemas" => Some(file.clone()),
                _ => return Err(usage.into()),
            };
            let (commit, root) = (commit.clone(), root.clone());
            let plan = tokio::task::spawn_blocking(move || {
                let mut value = server::snowflake::provision(
                    &config,
                    &commit,
                    Path::new(&root),
                    schemas.as_deref().map(Path::new),
                )?;
                if let Some(prior) = prior {
                    server::snowflake::retain(&config, &mut value, &prior)?
                }
                Ok::<_, String>(value)
            })
            .await
            .map_err(|_| "Snowflake planning failed".to_string())??;
            println!("{plan}");
            return Ok(());
        }
    }
    if server::deploy::managed()
        && options
            .first()
            .is_some_and(|op| matches!(op.as_str(), "--deploy-once" | "--enqueue-pr"))
    {
        return Err("deploy: managed releases must use the pinned Helm hook".into());
    }
    if let [op, base, number, head] = options {
        if op == "--github-init-pr" {
            let (base, number, head) = (
                base.clone(),
                number.parse::<u64>().map_err(|_| "invalid PR number")?,
                head.clone(),
            );
            return tokio::task::spawn_blocking(move || {
                server::deploy::github::init_pr(&config, &base, number, &head)
            })
            .await
            .map_err(|_| "GitHub first PR initialization failed".to_string())?;
        }
    }
    if let [op, sha] = options {
        if op == "--first-release" {
            let base = sha.clone();
            let next = tokio::task::spawn_blocking(move || {
                server::deploy::github::first_release(&config, &base)
            })
            .await
            .map_err(|_| "GitHub first PR selection failed".to_string())??;
            println!("{next}");
            return Ok(());
        }
        if matches!(op.as_str(), "--github-init" | "--github-resume") {
            let (op, sha) = (op.clone(), sha.clone());
            return tokio::task::spawn_blocking(move || {
                server::deploy::github::operator(&config, &op, &sha)
            })
            .await
            .map_err(|_| "GitHub operator command failed".to_string())?;
        }
    }
    if options.first().is_some_and(|op| {
        !matches!(
            op.as_str(),
            "--init" | "--status" | "--pr-status" | "--attest"
        )
    }) {
        server::deploy::github::check(&config).await?;
    }
    // Snowflake has its own journal. Attestation and Helm selection are
    // independent of the profile and the daemon dispatches by profile itself.
    if config.profile == SchemaProfile::Snowflake
        && options.first().is_some_and(|option| {
            !matches!(
                option.as_str(),
                "--attest" | "--next-release" | "--stage-pr"
            )
        })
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
            let ticket =
                tokio::task::spawn_blocking(move || server::deploy::enqueue(&config, number))
                    .await
                    .map_err(|_| "deploy: enqueue failed".to_string())??;
            println!("{}", serde_json::json!({"ticket":ticket}));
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
        [option] if option == "--next-release" => {
            let next =
                tokio::task::spawn_blocking(move || server::deploy::github::next_release(&config))
                    .await
                    .map_err(|_| "deploy: release selection failed".to_string())??;
            println!("{next}");
            Ok(())
        }
        [option, number, head] if option == "--stage-pr" => {
            let number = number.parse::<u64>().map_err(|_| "invalid PR number")?;
            let head = head.clone();
            tokio::task::spawn_blocking(move || server::deploy::stage(&config, number, &head))
                .await
                .map_err(|_| "deploy: stage failed".to_string())?
        }
        [option] if option == "--deploy-once" => {
            let report = tokio::task::spawn_blocking(move || server::deploy::once(&config))
                .await
                .map_err(|_| "deploy: step failed".to_string())??;
            println!(
                "{}",
                serde_json::to_string(&report).map_err(|e| e.to_string())?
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
