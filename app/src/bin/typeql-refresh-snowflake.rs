//! Single-exchange, consumer-owned Snowflake refresh adapter.
use std::io::{self, Read};
use typeql_lsp::{connectors::snowflake, workspace::Workspace};
use typeql_protocol::{protocol::MAX_MESSAGE_BYTES, refresh::AdapterResponse};

fn main() -> Result<(), &'static str> {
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
        _ => return Err("expected one refresh request on stdin"),
    }
    Workspace::verify_executable().map_err(|_| "incompatible Snowflake refresh executable")?;
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(MAX_MESSAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read refresh request")?;
    let request = (bytes.len() <= MAX_MESSAGE_BYTES)
        .then(|| serde_json::from_slice(&bytes).ok())
        .flatten();
    let response = match request {
        Some(request) => snowflake::respond(request)?,
        None => AdapterResponse::Error("refresh: invalid or oversized request".into()),
    };
    serde_json::to_writer(io::stdout().lock(), &response)
        .map_err(|_| "cannot send refresh response")
}
