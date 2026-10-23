//! Optional development runner, distributed separately from the runtime executable.
#[path = "../../examples/support/sql.rs"]
mod sql;
#[global_allocator]
static ALLOCATOR: typeql_core::Allocator = typeql_core::Allocator;
fn main() {
    let result = std::panic::catch_unwind(|| -> Result<(), String> {
        let args: Vec<_> = std::env::args().skip(1).collect();
        let first = args
            .first()
            .ok_or("usage: typeql-check MODULE [GROUP] | --fixtures FILE [GROUP]")?;
        let (groups, filter) = if first == "--fixtures" {
            let file = args.get(1).ok_or("missing fixture file")?;
            (
                serde_json::from_slice::<serde_json::Value>(
                    &std::fs::read(file).map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string())?,
                args.get(2),
            )
        } else {
            let w = typeql_lsp::workspace::Workspace::discover()?;
            let selected = w.library.join("bin").join(if cfg!(windows) {
                "typeql-check.exe"
            } else {
                "typeql-check"
            });
            if std::env::var_os("TYPEQL_SELECTED_CHECKER").is_none()
                && selected.is_file()
                && std::env::current_exe()
                    .ok()
                    .and_then(|p| p.canonicalize().ok())
                    != selected.canonicalize().ok()
            {
                let status = std::process::Command::new(&selected)
                    .args(&args)
                    .env("TYPEQL_SELECTED_CHECKER", &selected)
                    .status()
                    .map_err(|e| e.to_string())?;
                std::process::exit(status.code().unwrap_or(1));
            }
            w.verify()?;
            (typeql_lsp::cli::fixtures(&w, first)?, args.get(1))
        };
        let mut total = 0;
        let mut count = 0;
        for (name, group) in groups.as_object().ok_or("fixture groups must be object")? {
            if filter.is_some_and(|f| f != name) {
                continue;
            }
            eprintln!("checking {name}");
            let n = sql::check(group, group["normalize_dates"].as_bool().unwrap_or(true));
            println!("{name}: {n} SQL checks passed");
            total += n;
            count += 1;
        }
        if count == 0 {
            return Err("no fixture groups matched".into());
        }
        println!("{total} SQL checks in {count} groups passed");
        Ok(())
    });
    match result {
        Ok(Ok(())) => (),
        Ok(Err(e)) => {
            eprintln!("{e}");
            std::process::exit(1)
        }
        Err(_) => std::process::exit(1),
    }
}

#[cfg(test)]
mod allocator_tests {
    #[test]
    fn binary_allocator_records_semantic_requests() {
        let engine = typeql_core::Engine::memory().unwrap();
        engine
            .request(serde_json::json!({"operation":"diagnostics","enabled":true}))
            .unwrap();
        engine
            .request(serde_json::json!({"operation":"allocate"}))
            .unwrap();
        let stats = engine
            .request(serde_json::json!({"operation":"diagnostics"}))
            .unwrap();
        assert!(stats["rust_allocations"].as_u64().unwrap() > 0, "{stats}");
    }
}
