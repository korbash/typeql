//! CLI/LSP/HTTP integration with an unrelated consumer and a runtime-only PATH.
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

struct Temporary(PathBuf);
impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn command(binary: &Path, project: &Path, path: &Path) -> Command {
    let mut cmd = Command::new(binary);
    cmd.current_dir(project)
        .env("TYPEQL_ROOT", project)
        .env("PATH", path)
        .env("TYPEQL_EXPLORER_AUTOSTART", "0")
        .env_remove("TYPEQL_PROJECT_MODULE")
        .env_remove("TYPEQL_LIBRARY_ROOT")
        .env_remove("LUA_PATH");
    cmd
}
fn send(child: &mut Child, message: Value) {
    let body = serde_json::to_vec(&message).unwrap();
    let stdin = child.stdin.as_mut().unwrap();
    write!(stdin, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
    stdin.write_all(&body).unwrap();
    stdin.flush().unwrap();
}
#[test]
#[ignore = "requires release artifacts and the built Angular frontend; run make layout-check"]
fn separate_project_runtime() {
    let source_sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let selected_sdk = std::env::var_os("TYPEQL_TEST_PACKAGE").map(PathBuf::from);
    let sdk = selected_sdk.as_deref().unwrap_or(source_sdk);
    let binary = sdk.join(format!("bin/typeql{}", std::env::consts::EXE_SUFFIX));
    let temporary = Temporary(
        std::env::temp_dir().join(format!("typeql layout 'quotes' {}", uuid::Uuid::new_v4())),
    );
    let project = temporary.0.join("consumer");
    let path = temporary.0.join("tools");
    fs::create_dir_all(project.join("lua/acme")).unwrap();
    fs::create_dir_all(&path).unwrap();
    // No external language runtimes are available to the tested entry points.
    fs::write(
        project.join("typeql.json"),
        json!({"library":sdk,"entrypoint":"acme.model"}).to_string(),
    )
    .unwrap();
    fs::write(
        project.join("lua/acme/model.lua"),
        r#"local tq = require('typeql')
local inventory=tq.namespace('inventory')
inventory.Item=tq.dimension()
local Item=inventory.Item:with_namespace(inventory)
Item:declare('id',tq.String,{inverse=true})
Item:declare('label',tq.String)
local items=Item:materialized_as{database='inventory',table='items'}
items.id=items.id
items.label=items.label
local tables=tq.namespace('inventory_tables')
tables.ITEMS=items
Item:from{tables.ITEMS}
require('consumer')
return Item
"#,
    )
    .unwrap();
    let source =
        "local tq = require('typeql')\nlocal inventory = tq.use('inventory')\nlocal value = inventory.Item.label\nreturn tq.Unit\n";
    fs::write(project.join("consumer.lua"), source).unwrap();
    let mut cli = Process(
        command(&binary, &project, &path)
            .arg("sql")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(status) = cli.0.try_wait().unwrap() {
            assert!(status.success());
            let mut sql = String::new();
            cli.0
                .stdout
                .take()
                .unwrap()
                .read_to_string(&mut sql)
                .unwrap();
            assert!(
                crate::declarations_api::sql_execution::profile(&sql)
                    .occurrences(r#"table:"inventory"."items""#)
                    > 0,
                "{sql}"
            );
            break;
        }
        assert!(Instant::now() < deadline, "CLI timeout");
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut lsp = Process(
        command(&binary, &project, &path)
            .arg("--stdio")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut reader = BufReader::new(lsp.0.stdout.take().unwrap());
    let (tx, rx) = mpsc::channel();
    let reader_thread = std::thread::spawn(move || loop {
        let mut length = None;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            if line == "\r\n" {
                break;
            }
            if let Some(v) = line.strip_prefix("Content-Length:") {
                length = Some(v.trim().parse::<usize>().unwrap());
            }
        }
        let mut body = vec![0; length.unwrap()];
        if reader.read_exact(&mut body).is_err() {
            return;
        }
        if tx
            .send(serde_json::from_slice::<Value>(&body).unwrap())
            .is_err()
        {
            return;
        }
    });
    let response = |id: i64| {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let value = rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("LSP timeout");
            if value["id"] == id {
                break value;
            }
        }
    };
    let uri = typeql_lsp::platform::file_uri(&project);
    send(
        &mut lsp.0,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"rootUri":uri,"capabilities":{}}}),
    );
    assert!(response(1).get("result").is_some());
    send(
        &mut lsp.0,
        json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
    );
    let document = format!("{uri}/consumer.lua");
    send(
        &mut lsp.0,
        json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":document,"languageId":"lua","version":1,"text":source}}}),
    );
    send(
        &mut lsp.0,
        json!({"jsonrpc":"2.0","id":2,"method":"textDocument/hover","params":{"textDocument":{"uri":document},"position":{"line":2,"character":31}}}),
    );
    let hover = response(2);
    assert!(!hover["result"].is_null(), "{hover}");
    assert!(hover.to_string().contains("String"), "{hover}");
    drop(lsp);
    reader_thread.join().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let log_path = temporary.0.join("http.log");
    let log = fs::File::create(&log_path).unwrap();
    let mut server = Process(
        command(&binary, &project, &path)
            .arg("--web")
            .env("PORT", port.to_string())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap(),
    );
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(60))
        .no_proxy()
        .build()
        .unwrap();
    let base = format!("http://127.0.0.1:{port}");
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Ok(response) = client.get(format!("{base}/api/health")).send() {
            if response.status().is_success() {
                let value: Value = response.json().unwrap();
                assert_eq!(value["runtime"], "rust");
                break;
            }
        }
        assert!(
            server.0.try_wait().unwrap().is_none() && Instant::now() < deadline,
            "HTTP startup failed: {}",
            fs::read_to_string(&log_path).unwrap()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(client
        .get(format!("{base}/"))
        .send()
        .unwrap()
        .status()
        .is_success());
    let deadline = Instant::now() + Duration::from_secs(5);
    let token = loop {
        let log = fs::read_to_string(&log_path).unwrap();
        if let Some(token) = log
            .lines()
            .find_map(|line| line.split_once("#typeql-token=").map(|(_, token)| token))
        {
            break token.to_owned();
        }
        assert!(Instant::now() < deadline, "HTTP capability missing: {log}");
        std::thread::sleep(Duration::from_millis(10));
    };
    let hover: Value = client
        .post(format!("{base}/api/code/lsp"))
        .header("X-TypeQL-Token", &token)
        .json(&json!({"operation":"hover","path":"lua/acme/model.lua","position":{"line":2,"character":11}}))
        .send().unwrap().error_for_status().unwrap().json().unwrap();
    assert!(
        hover["contents"]["value"]
            .as_str()
            .is_some_and(|value| value.contains("inventory.Item")),
        "{hover}"
    );
    let files: Vec<String> = client
        .get(format!("{base}/api/code/files"))
        .header("X-TypeQL-Token", token)
        .send()
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert!(files.iter().any(|p| p == "lua/acme/model.lua"));
    assert!(files
        .iter()
        .all(|p| p == "consumer.lua" || p == "lua/acme/model.lua"));
    println!("Separate project CLI + LSP + Rust HTTP passed with runtime-only PATH");
}
