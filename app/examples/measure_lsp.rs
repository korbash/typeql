//! One fresh stdio LSP, real hover/completion/definition, then full shutdown.
//! Wrap with measure_process to sample end-to-end process-tree memory.
use serde_json::{json, Value};
use std::{
    env, fs,
    io::BufReader,
    path::Path,
    process::{Child, Command, Stdio},
    time::Instant,
};
use typeql_lsp::{
    platform::file_uri,
    protocol::{read_message, write_message},
};
struct Owner(Child);
impl Drop for Owner {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.len() != 6 {
        return Err(
            "usage: measure_lsp ROOT BINARY FILE LINE HOVER_COLUMN COMPLETION_COLUMN (zero based)"
                .into(),
        );
    }
    let root = Path::new(&args[0]);
    let file = root.join(&args[2]);
    let source = fs::read_to_string(&file)?;
    let line: usize = args[3].parse()?;
    let hover: usize = args[4].parse()?;
    let completion: usize = args[5].parse()?;
    let mut owner = Owner(
        Command::new(&args[1])
            .arg("--stdio")
            .current_dir(root)
            .env("TYPEQL_SELECTED_LAUNCHER", "measurement")
            .env("TYPEQL_EXPLORER_AUTOSTART", "0")
            .env("TYPEQL_EDITOR_BRIDGE", "0")
            .env("TYPEQL_STORAGE_TRACE", "1")
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_STORE_FILE")
            .env_remove("TYPEQL_STORE_INPUTS")
            .env_remove("TYPEQL_STORE_INPUTS_FILE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?,
    );
    let mut input = owner.0.stdin.take().unwrap();
    let mut output = BufReader::new(owner.0.stdout.take().unwrap());
    let mut request = |id: u64,
                       method: &str,
                       params: Value|
     -> Result<(Value, f64), Box<dyn std::error::Error>> {
        let start = Instant::now();
        write_message(
            &mut input,
            &json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
        )?;
        loop {
            let message = read_message(&mut output)?.ok_or("LSP exited")?;
            if message["id"] == id {
                if message.get("error").is_some() {
                    return Err(message.to_string().into());
                }
                return Ok((
                    message["result"].clone(),
                    start.elapsed().as_secs_f64() * 1000.,
                ));
            }
        }
    };
    let (_, initialize_ms) = request(1, "initialize", json!({}))?;
    // didOpen and the first hover share one measured interval.
    drop(request);
    let open_started = Instant::now();
    write_message(
        &mut input,
        &json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":file_uri(&file),"languageId":"lua","version":1,"text":source}}}),
    )?;
    let mut phases = serde_json::Map::new();
    let mut results = serde_json::Map::new();
    for (id, operation, column) in [
        (2, "hover", hover),
        (3, "completion", completion),
        (4, "definition", hover),
        (5, "hover_repeat", hover),
    ] {
        let start = Instant::now();
        let method = if operation == "hover_repeat" {
            "hover"
        } else {
            operation
        };
        write_message(
            &mut input,
            &json!({"jsonrpc":"2.0","id":id,"method":format!("textDocument/{method}"),"params":{"textDocument":{"uri":file_uri(&file)},"position":{"line":line,"character":column}}}),
        )?;
        let response = loop {
            let message = read_message(&mut output)?.ok_or("LSP exited")?;
            if message["id"] == id {
                break message;
            }
        };
        let wall_ms = if id == 2 {
            open_started.elapsed()
        } else {
            start.elapsed()
        }
        .as_secs_f64()
            * 1000.;
        let value = &response["result"];
        if response.get("error").is_some()
            || value.is_null()
            || method == "completion"
                && value["items"]
                    .as_array()
                    .is_none_or(|items| items.is_empty())
        {
            return Err(format!("{operation} did not return a useful result: {response}").into());
        }
        phases.insert(operation.into(), json!({"wall_ms":wall_ms}));
        results.insert(operation.into(), value.clone());
    }
    write_message(
        &mut input,
        &json!({"jsonrpc":"2.0","id":6,"method":"shutdown","params":null}),
    )?;
    loop {
        if read_message(&mut output)?.ok_or("LSP exited before shutdown")?["id"] == 6 {
            break;
        }
    }
    write_message(
        &mut input,
        &json!({"jsonrpc":"2.0","method":"exit","params":null}),
    )?;
    if !owner.0.wait()?.success() {
        return Err("LSP shutdown failed".into());
    }
    println!(
        "{}",
        json!({"initialize_ms":initialize_ms,"phases":phases,"results":results,"default_disk_store":true,"full_lsp_shutdown":true})
    );
    Ok(())
}
