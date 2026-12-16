//! Optional development runner, distributed separately from the runtime executable.
#[path = "../../examples/support/sql.rs"]
mod sql;
#[path = "typeql_check/probes.rs"]
mod probes;
use std::io::Read;
use typeql_lsp::web::{settings::Settings, snowflake::Snowflake, QueryBackend};
#[global_allocator]
static ALLOCATOR: typeql_core::Allocator = typeql_core::Allocator;
fn main() {
    let result = std::panic::catch_unwind(|| -> Result<(), String> {
        let args: Vec<_> = std::env::args().skip(1).collect();
        let first = args.first().ok_or(
            "usage: typeql-check MODULE [GROUP] | --fixtures FILE [GROUP] | --profile SQL...",
        )?;
        if first == "--sdk-revision" {
            println!(
                "{}",
                typeql_lsp::workspace::Workspace::BUILD_REVISION.unwrap_or_default()
            );
            return Ok(());
        }
        if first == "--sdk-checksums" {
            println!(
                "{}",
                typeql_lsp::workspace::Workspace::BUILD_CHECKSUMS.unwrap_or_default()
            );
            return Ok(());
        }
        typeql_lsp::workspace::Workspace::verify_executable()?;
        if first == "--snowflake-native-timestamp" {
            return native_timestamp_fixture();
        }
        if first == "--probes" {
            return probes::run(&args[1..]);
        }
        if first == "--profile" {
            if args.len() < 2 {
                return Err("provide at least one SQL file to profile".into());
            }
            let mut measurements = serde_json::Map::new();
            for file in &args[1..] {
                let query =
                    std::fs::read_to_string(file).map_err(|error| format!("{file}: {error}"))?;
                measurements.insert(file.clone(), sql::query_profile(&query));
            }
            println!("{}", serde_json::Value::Object(measurements));
            return Ok(());
        }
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

fn native_timestamp_fixture() -> Result<(), String> {
    let root = std::env::current_dir().map_err(|error| error.to_string())?;
    let settings = Settings::load(&root).map_err(|error| error.message)?;
    if settings.read_scope.is_some() {
        return Err("The native timestamp fixture requires a standalone connection".into());
    }
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| error.to_string())?;
    let mut preview: serde_json::Value =
        serde_json::from_str(&input).map_err(|error| error.to_string())?;
    let compiled = preview["sql"].as_str().ok_or("missing fixture SQL")?;
    let physical = r#""fixture"."native_clock""#;
    if !compiled.contains(physical) {
        return Err("fixture SQL does not read native_clock".into());
    }
    let compiled = compiled.replace(physical, r#""native_clock""#);
    // Exercise all physical timestamp carriers without creating persistent
    // objects. The seed vanishes unless SQL API applied the UTC session.
    let seed = r#""native_clock" AS (
  SELECT
    1 AS "ID",
    CAST('2024-03-31 23:30:15.123456789' AS TIMESTAMP_NTZ) AS "MOMENT",
    CAST(TO_TIMESTAMP_TZ('2024-04-01T01:30:15.123456789+02:00') AS TIMESTAMP_LTZ) AS "LTZ",
    TO_TIMESTAMP_TZ('2024-03-31T19:30:15.123456789-04:00') AS "TZ",
    DATE '2024-03-31' AS "DAY",
    '2024-04-01T01:30:15.123456789+02:00' AS "TEXT"
  WHERE TO_CHAR(CURRENT_TIMESTAMP(), 'TZH:TZM') =
        TO_CHAR(CONVERT_TIMEZONE('UTC', CURRENT_TIMESTAMP()), 'TZH:TZM')
)"#;
    let sql = if let Some(rest) = compiled.strip_prefix("WITH\n") {
        format!("WITH {seed},\n{rest}")
    } else {
        format!("WITH {seed}\n{compiled}")
    };
    preview["sql"] = sql.into();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    let result = runtime
        .block_on(async {
            let database = settings.snowflake.database.clone();
            Snowflake::new(settings.snowflake, &settings.execution)?
                .execute(
                    database,
                    preview,
                    serde_json::json!({}),
                    1,
                    tokio_util::sync::CancellationToken::new(),
                )
                .await
        })
        .map_err(|error| error.message)?;
    println!("{result}");
    Ok(())
}

#[cfg(test)]
mod allocator_tests {
    #[test]
    fn binary_allocator_records_semantic_requests() {
        let engine = typeql_core::Engine::memory().unwrap();
        engine.engine_diagnostics(Some(true)).unwrap();
        engine.storage_stats().unwrap();
        let stats = engine.engine_diagnostics(None).unwrap();
        assert!(stats.rust_allocations > 0, "{stats:?}");
    }
}
