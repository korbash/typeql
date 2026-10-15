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
fn executable(name: &str) -> PathBuf {
    let direct = PathBuf::from(name);
    if direct.is_absolute() && direct.is_file() {
        return direct;
    }
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|p| p.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("missing {name}"))
}
fn command(binary: &Path, project: &Path, path: &Path) -> Command {
    let mut cmd = Command::new(binary);
    cmd.current_dir(project)
        .env("TYPEQL_ROOT", project)
        .env("PATH", path)
        .env(
            "TYPEQL_LUA",
            path.join(format!("lua{}", std::env::consts::EXE_SUFFIX)),
        )
        .env("TYPEQL_EXPLORER_AUTOSTART", "0")
        .env_remove("TYPEQL_PROJECT_MODULE")
        .env_remove("TYPEQL_LIBRARY_ROOT")
        .env_remove("TYPEQL_CORE_LIBRARY")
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
#[ignore = "requires release/native artifacts and the built Angular frontend; run make layout-check"]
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
    // Neither Python nor Node/npm is available to ANY tested entry point.
    let lua = executable(&typeql_lsp::platform::lua().unwrap().to_string_lossy());
    fs::copy(
        &lua,
        path.join(format!("lua{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    #[cfg(windows)]
    for directory in std::iter::once(lua.parent().unwrap().to_path_buf())
        .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))
    {
        for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if name.ends_with(".dll")
                && ["lua", "libssl", "libcrypto"]
                    .iter()
                    .any(|prefix| name.starts_with(prefix))
            {
                fs::copy(entry.path(), path.join(entry.file_name())).unwrap();
            }
        }
    }
    fs::write(
        project.join("typeql.json"),
        json!({"library":sdk,"entrypoint":"acme.model"}).to_string(),
    )
    .unwrap();
    fs::write(project.join("lua/acme/model.lua"),r#"local tq = require('typeql')
local p = tq.project { name = 'acme' }
local Item = p:dimension('Item', tq.String)
p:metric(Item, 'id', tq.String, {inverse=true})
p:metric(Item, 'label', tq.String)
local Items = p:table('items', { id=Item.id, label=Item.label })
Item:from(Items)
p:export { inventory = { Item=Item } }
return function() return {project=p,base={Item=Item},dimensions={},tables={},metrics={},queries={}} end
"#).unwrap();
    let source =
        "local m = require('acme.model')()\nlocal value = m.base.Item.label\nreturn value\n";
    fs::write(project.join("consumer.lua"), source).unwrap();
    fs::write(
        project.join("check.lua"),
        r#"local tq=require('typeql')
local model=require('acme.model')()
local sql=tq.compile_sql(tq.result('Items',{id=model.base.Item.id,label=model.base.Item.label}))
assert(sql:find('items',1,true))
assert(not package.loaded['starpets.project'])
print('separate project SQL OK')
"#,
    )
    .unwrap();
    let mut cli = Process(
        command(&binary, &project, &path)
            .args(["--run", "check.lua"])
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(status) = cli.0.try_wait().unwrap() {
            assert!(status.success());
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
        json!({"jsonrpc":"2.0","id":2,"method":"textDocument/hover","params":{"textDocument":{"uri":document},"position":{"line":1,"character":28}}}),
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
    let catalog: Value = client
        .get(format!("{base}/api/catalog"))
        .send()
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert!(
        catalog
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["name"] == "base.Item"),
        "{catalog}"
    );
    let files: Vec<String> = client
        .get(format!("{base}/api/code/files"))
        .send()
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert!(files.iter().any(|p| p == "lua/acme/model.lua"));
    assert!(files
        .iter()
        .all(|p| !p.contains("typeql/") && !p.contains("starpets/")));
    println!("Separate project CLI + LSP + Rust HTTP passed with runtime-only PATH");
}
