//! Released SQLite refresh executor. The library holds its implementation,
//! which the TypeQL Server and the refresh_sqlite example also run.
use typeql_lsp::{server::refresh_sqlite, workspace::Workspace};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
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
        _ => return Err("expected one refresh request on stdin".into()),
    }
    Workspace::verify_executable().map_err(|_| "incompatible SQLite refresh executable")?;
    refresh_sqlite::run_stdio()
}
