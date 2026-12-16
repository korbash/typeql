//! Released SQLite data-tests executor of the TypeQL Server. It answers one
//! StatisticsManifest on stdin for the files the scheduler pins and names in
//! TYPEQL_REFRESH_SQLITE and TYPEQL_REFRESH_RAW, with the scope and slice from
//! TYPEQL_REFRESH_SCOPE and TYPEQL_DATA_TESTS_SLICE. Jobs run through the
//! test-only Snowflake subset adapter of the data_tests_sqlite example. Both
//! modules are tested in their own targets, so test builds leave them out.
#[cfg(not(test))]
#[path = "../../examples/support/data_tests.rs"]
mod data_tests;
#[cfg(not(test))]
#[allow(dead_code)]
#[path = "../../examples/support/sql.rs"]
mod sql_execution;

#[cfg(not(test))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::{env, io, path::Path};
    use typeql_lsp::workspace::Workspace;
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [flag] if flag == "--sdk-revision" => {
            println!("{}", Workspace::BUILD_REVISION.unwrap_or_default());
            return Ok(());
        }
        [flag] if flag == "--sdk-checksums" => {
            println!("{}", Workspace::BUILD_CHECKSUMS.unwrap_or_default());
            return Ok(());
        }
        [] => (),
        _ => return Err("expected one data-tests manifest on stdin".into()),
    }
    Workspace::verify_executable().map_err(|_| "incompatible SQLite data-tests executable")?;
    let manifest = serde_json::from_reader(io::stdin().lock())?;
    let run = data_tests::server(
        manifest,
        Path::new(&env::var("TYPEQL_REFRESH_SQLITE")?),
        env::var_os("TYPEQL_REFRESH_RAW").as_deref().map(Path::new),
        &serde_json::from_str(&env::var("TYPEQL_REFRESH_SCOPE")?)?,
        &env::var("TYPEQL_DATA_TESTS_SLICE")?,
    )?;
    serde_json::to_writer(io::stdout().lock(), &run)?;
    Ok(())
}
