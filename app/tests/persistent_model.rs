//! Real process boundaries: a saved model must survive the CLI and LSP owners.
use serde_json::{json, Value};
use std::{
    fs,
    io::BufReader,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio},
    time::{Duration, Instant},
};
use typeql_lsp::{
    platform::file_uri,
    protocol::{read_message, write_message},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("typeql persisted model {}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("lua/demo")).unwrap();
        let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        fs::write(
            root.join("typeql.json"),
            json!({"library":sdk,"entrypoint":"demo.model"}).to_string(),
        )
        .unwrap();
        fs::write(
            root.join("lua/demo/model.lua"),
            r#"
local tq=require('typeql')
return function()
  local builds=assert(io.open('factory-runs','a')); builds:write('x'); builds:close()
  local p=tq.project{name='persisted'}
  local Item=p:dimension{name='Item',identity=tq.Number,metrics={field=tq.returns(tq.String)}}
  Item:from(p:table('items',{id=Item.id,field=Item.field}))
  local rows=function() return Item:select{'field'} end
  p:export{core={Item=Item,rows=rows}}
  return {project=p,dimensions={Item=Item},queries={rows=rows}}
end
"#,
        )
        .unwrap();
        Self(root)
    }
    fn command(&self) -> Command {
        let mut command = Command::new(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "target/release/typeql-lsp{}",
            std::env::consts::EXE_SUFFIX
        )));
        command
            .current_dir(&self.0)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_LSP_TRUST_PROJECT", "1")
            .env("TYPEQL_EXPLORER_AUTOSTART", "0")
            .env("TYPEQL_EDITOR_BRIDGE", "0")
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_STORE_FILE")
            .env_remove("TYPEQL_STORE_INPUTS")
            .env_remove("TYPEQL_STORE_INPUTS_FILE");
        command
    }
    #[track_caller]
    fn run(&self, args: &[&str]) -> Output {
        let mut child = self
            .command()
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let started = Instant::now();
        while child.try_wait().unwrap().is_none() {
            if started.elapsed() > Duration::from_secs(30) {
                child.kill().unwrap();
                panic!("CLI blocked behind an idle LSP owner");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }
    fn runs(&self) -> (usize, usize) {
        // Instrumentation must not itself make a module impure. Count real
        // loader publications in the journal instead of top-level file writes.
        let modules = fs::read_dir(self.0.join(".typeql/logs"))
            .unwrap()
            .flatten()
            .filter_map(|entry| fs::read_to_string(entry.path()).ok())
            .flat_map(|text| {
                text.lines()
                    .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                    .collect::<Vec<_>>()
            })
            .filter(|event| {
                event["event"] == "module"
                    && event["details"]["name"] == "demo.model"
                    && event["details"]["executed"] == true
            })
            .count();
        (
            modules,
            fs::read(self.0.join("factory-runs")).unwrap().len(),
        )
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self
            .command()
            .args(["owner", "stop"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if std::thread::panicking() {
            eprintln!(
                "persistent model failure logs retained at {}",
                self.0.display()
            );
        } else {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
struct Lsp {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: u64,
}
impl Lsp {
    fn new(fixture: &Fixture) -> Self {
        let mut child = fixture
            .command()
            .arg("--stdio")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut server = Self {
            child,
            input,
            output,
            next: 0,
        };
        server.request("initialize", json!({}));
        write_message(
            &mut server.input,
            &json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
        )
        .unwrap();
        server
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = self.next;
        write_message(
            &mut self.input,
            &json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
        )
        .unwrap();
        loop {
            let message = read_message(&mut self.output).unwrap().expect("LSP exited");
            if message["id"] == id {
                assert!(message.get("error").is_none(), "{message}");
                return message["result"].clone();
            }
        }
    }
    fn open(&mut self, path: &Path, source: &str) {
        write_message(&mut self.input,&json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":file_uri(path),"languageId":"lua","version":1,"text":source}}})).unwrap();
    }
    fn hover(&mut self, path: &Path, line: usize, character: usize) -> String {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let result=self.request("textDocument/hover",json!({"textDocument":{"uri":file_uri(path)},"position":{"line":line,"character":character}}));
            if !matches!(
                result["data"]["freshness"]["state"].as_str(),
                Some("preparing" | "stale")
            ) {
                return result["contents"]["value"]
                    .as_str()
                    .expect("hover markdown")
                    .into();
            }
            assert!(
                Instant::now() < deadline,
                "hover never became current: {result}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}
impl Drop for Lsp {
    fn drop(&mut self) {
        self.request("shutdown", Value::Null);
        write_message(
            &mut self.input,
            &json!({"jsonrpc":"2.0","method":"exit","params":null}),
        )
        .unwrap();
        assert!(self.child.wait().unwrap().success());
    }
}

#[test]
fn initialize_and_shutdown_remain_responsive_while_preparation_waits_for_database_lock() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.0.join(".typeql")).unwrap();
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(fixture.0.join(".typeql/model.redb.lock"))
        .unwrap();
    lock.lock().unwrap();
    let mut child = fixture
        .command()
        .arg("--stdio")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let (send, receive) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        while let Ok(Some(message)) = read_message(&mut output) {
            if send.send(message).is_err() {
                break;
            }
        }
    });
    for (id, method) in [(1, "initialize"), (2, "shutdown")] {
        write_message(
            &mut input,
            &json!({"jsonrpc":"2.0","id":id,"method":method,"params":{}}),
        )
        .unwrap();
        let reply = receive.recv_timeout(Duration::from_secs(5));
        if reply.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let reply = reply.expect("LSP protocol blocked on background DB preparation");
        assert_eq!(reply["id"], id);
        assert!(reply.get("error").is_none(), "{reply}");
    }
    write_message(&mut input, &json!({"jsonrpc":"2.0","method":"exit"})).unwrap();
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if start.elapsed() > Duration::from_secs(5) {
            child.kill().unwrap();
            let _ = child.wait();
            panic!("shutdown failed to cancel a preparing worker");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(status.success());
    reader.join().unwrap();
    assert!(!fixture.0.join("factory-runs").exists());
    assert!(fs::read_dir(fixture.0.join(".typeql"))
        .unwrap()
        .all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("input-snapshot-")
        }));
    drop(lock);
}

#[test]
fn restored_identity_metric_keeps_its_owner_without_rebuilding_the_registry() {
    let fixture = Fixture::new();
    let model = fixture.0.join("lua/demo/model.lua");
    let source = fs::read_to_string(&model).unwrap()
        .replace("  local rows=function()", "  local identity=Item.id\n  local identity_field=function() return identity.field end\n  local rows=function()")
        .replace("rows=rows}}", "rows=rows,identity_field=identity_field}}");
    fs::write(&model, source).unwrap();
    fixture.run(&["inspect", "dimensions.Item"]);
    assert_eq!(fixture.runs(), (1, 1));
    let first = fixture.run(&["sql", "identity_field"]).stdout;
    assert!(String::from_utf8_lossy(&first).contains("FIELD"));
    assert_eq!(first, fixture.run(&["sql", "identity_field"]).stdout);
    assert_eq!(fixture.runs(), (1, 1));
}

#[test]
fn set_union_fact_identity_survives_saved_plan_and_result_restarts() {
    let fixture = Fixture::new();
    let model = fixture.0.join("lua/demo/model.lua");
    let source = fs::read_to_string(&model).unwrap().replace(
        "local rows=function() return Item:select{'field'} end",
        "local rows=function() return tq.one_of{Item:select{'field'},Item:select{'field'}} end",
    );
    fs::write(&model, source).unwrap();
    fixture.run(&["inspect", "dimensions.Item"]);
    assert_eq!(fixture.runs(), (1, 1));
    let first = fixture.run(&["sql", "rows"]).stdout;
    assert!(String::from_utf8_lossy(&first).contains("__typeql_fact_identity"));
    assert_eq!(first, fixture.run(&["sql", "rows"]).stdout);
    assert_eq!(fixture.runs(), (1, 1));
}

#[test]
fn default_disk_model_serves_cli_and_restarted_lsp_without_reexecuting_modules() {
    let fixture = Fixture::new();
    // Building the registry does not execute the SQL callable. Its first call
    // in a fresh process must bind saved lexical references without a rebuild.
    fixture.run(&["inspect", "dimensions.Item"]);
    let sql = fixture.run(&["sql", "rows"]).stdout;
    assert!(fixture.0.join(".typeql/model.redb").is_file());
    assert_eq!(fixture.runs(), (1, 1));
    let source = "local m=require('demo.model')()\nlocal result=m.dimensions.Item.field\n";
    let path = fixture.0.join("view.lua");
    let character = "local result=m.dimensions.Item.f".len();
    for _ in 0..2 {
        let mut lsp = Lsp::new(&fixture);
        lsp.open(&path, source);
        assert!(lsp.hover(&path, 1, character).contains("String"));
        let completion=lsp.request("textDocument/completion",json!({"textDocument":{"uri":file_uri(&path)},"position":{"line":1,"character":"local result=m.dimensions.Item.".len()}}));
        assert!(
            completion["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["label"] == "field"),
            "{completion}"
        );
        let definition=lsp.request("textDocument/definition",json!({"textDocument":{"uri":file_uri(&path)},"position":{"line":1,"character":character}}));
        assert_eq!(
            definition["uri"],
            file_uri(&fixture.0.join("lua/demo/model.lua"))
        );
        // The retained LSP owner must not lock out an independent CLI process.
        assert_eq!(sql, fixture.run(&["sql", "rows"]).stdout);
        assert_eq!(fixture.runs(), (1, 1));
    }
    // A declaration inside the saved builder uses persisted lexical bindings.
    let model = fixture.0.join("lua/demo/model.lua");
    let source = fs::read_to_string(&model).unwrap();
    let offset = source.find("Item=p:dimension").unwrap();
    let prefix = &source[..offset];
    let mut lsp = Lsp::new(&fixture);
    lsp.open(&model, &source);
    assert!(lsp
        .hover(
            &model,
            prefix.bytes().filter(|b| *b == b'\n').count(),
            prefix.rsplit('\n').next().unwrap().len()
        )
        .contains("String"));
    assert_eq!(fixture.runs(), (1, 1));
}

#[test]
fn unsaved_model_is_private_and_the_next_client_reuses_saved_semantics() {
    let fixture = Fixture::new();
    let sql = fixture.run(&["sql", "rows"]).stdout;
    let model = fixture.0.join("lua/demo/model.lua");
    let saved_source = fs::read_to_string(&model).unwrap();
    let unsaved = saved_source.replace("tq.String", "tq.Bool");
    let view = fixture.0.join("view.lua");
    let source = "local m=require('demo.model')()\nlocal result=m.dimensions.Item.field\n";
    {
        let mut lsp = Lsp::new(&fixture);
        lsp.open(&model, &unsaved);
        lsp.open(&view, source);
        let hover = lsp.hover(&view, 1, "local result=m.dimensions.Item.f".len());
        assert!(hover.contains("true"), "{hover}");
        assert_eq!(sql, fixture.run(&["sql", "rows"]).stdout);
    }
    // An interrupted background attempt may already have written its test
    // counters. Only a completed saved model is reusable by the next client.
    let after_draft = fixture.runs();
    assert!(after_draft.0 >= 2 && after_draft.1 >= 2);
    assert_eq!(fs::read_to_string(&model).unwrap(), saved_source);
    {
        let mut lsp = Lsp::new(&fixture);
        lsp.open(&view, source);
        assert!(lsp
            .hover(&view, 1, "local result=m.dimensions.Item.f".len())
            .contains("String"));
    }
    assert_eq!(fixture.runs(), after_draft);
    // Contexts use memory layers and pin the shared read transaction. No
    // foundation or private database files are created, even while connected.
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let files: Vec<_> = fs::read_dir(fixture.0.join(".typeql/overlays"))
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        if files.is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "private context files retained: {files:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn killing_an_owner_mid_transaction_preserves_the_last_completed_model() {
    let fixture = Fixture::new();
    let script = fixture.0.join("crash.lua");
    fs::write(&script,"local n=require('typeql.native');n.request{operation='allocate'};local f=assert(io.open('.typeql/crash-ready','w'));f:write('ready');f:close();while true do end").unwrap();
    let sql = fixture.run(&["sql", "rows"]).stdout;
    let workspace = typeql_lsp::workspace::Workspace::load(&fixture.0).unwrap();
    let mut command = Command::new(workspace.syntax_helper_path());
    workspace.configure(&mut command);
    let mut child = command
        .arg("--run")
        .arg(script)
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !fixture.0.join(".typeql/crash-ready").is_file() {
        assert!(
            child.try_wait().unwrap().is_none(),
            "crash fixture exited early"
        );
        if start.elapsed() > Duration::from_secs(10) {
            child.kill().unwrap();
            panic!("crash fixture did not acquire the database");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(sql, fixture.run(&["sql", "rows"]).stdout);
    assert_eq!(fixture.runs(), (1, 1));
}

#[test]
fn saved_source_changes_invalidate_the_persisted_model() {
    let fixture = Fixture::new();
    fixture.run(&["sql", "rows"]);
    let model = fixture.0.join("lua/demo/model.lua");
    let changed = fs::read_to_string(&model)
        .unwrap()
        .replace("tq.String", "tq.Number");
    fs::write(&model, changed).unwrap();
    let view = fixture.0.join("view.lua");
    {
        let mut lsp = Lsp::new(&fixture);
        lsp.open(
            &view,
            "local m=require('demo.model')()\nlocal result=m.dimensions.Item.field\n",
        );
        assert!(lsp
            .hover(&view, 1, "local result=m.dimensions.Item.f".len())
            .contains("Number"));
    }
    assert_eq!(fixture.runs(), (2, 2));
    fixture.run(&["sql", "rows"]);
    assert_eq!(fixture.runs(), (2, 2));
}

#[test]
fn concurrent_cli_processes_share_one_completed_default_model() {
    let fixture = Fixture::new();
    let mut first = fixture
        .command()
        .args(["sql", "rows"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut second = fixture
        .command()
        .args(["sql", "rows"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while first.try_wait().unwrap().is_none() || second.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(30) {
            let _ = first.kill();
            let _ = second.kill();
            panic!("concurrent CLI owners did not release the store");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let first = first.wait_with_output().unwrap();
    let second = second.wait_with_output().unwrap();
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert_eq!(first.stdout, second.stdout);
    assert_eq!(fixture.runs(), (1, 1));
}

#[test]
fn first_unsaved_consumer_buffer_still_publishes_a_model_for_the_next_lsp_process() {
    let fixture = Fixture::new();
    let view = fixture.0.join("view.lua");
    for _ in 0..2 {
        let mut lsp = Lsp::new(&fixture);
        lsp.open(
            &view,
            "local m=require('demo.model')()\nlocal result=m.dimensions.Item.field\n",
        );
        assert!(lsp
            .hover(&view, 1, "local result=m.dimensions.Item.f".len())
            .contains("String"));
        assert_eq!(fixture.runs(), (1, 1));
    }
    fixture.run(&["sql", "rows"]);
    assert_eq!(fixture.runs(), (1, 1));
}

#[test]
#[ignore = "requires TYPEQL_PREVIOUS_RUNTIME with matching storage and semantics versions"]
fn compiled_engine_change_preserves_model_with_the_same_storage_and_semantics() {
    fn copy_tree(source: &Path, target: &Path) {
        fs::create_dir_all(target).unwrap();
        for entry in fs::read_dir(source).unwrap() {
            let entry = entry.unwrap();
            let to = target.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_tree(&entry.path(), &to);
            } else {
                fs::copy(entry.path(), to).unwrap();
            }
        }
    }
    let previous = std::env::var_os("TYPEQL_PREVIOUS_RUNTIME").expect("TYPEQL_PREVIOUS_RUNTIME");
    let fixture = Fixture::new();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let sdk = fixture.0.join("sdk");
    copy_tree(&source.join("lua"), &sdk.join("lua"));
    fs::create_dir_all(sdk.join("bin")).unwrap();
    fs::copy(source.join("sdk.json"), sdk.join("sdk.json")).unwrap();
    let binary = sdk.join(format!("bin/typeql{}", std::env::consts::EXE_SUFFIX));
    fs::copy(previous, &binary).unwrap();
    fs::write(
        fixture.0.join("typeql.json"),
        json!({"library":sdk,"entrypoint":"demo.model"}).to_string(),
    )
    .unwrap();
    let run = |args: &[&str]| {
        let output = Command::new(&binary)
            .args(args)
            .current_dir(&fixture.0)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_LSP_TRUST_PROJECT", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    };
    let old_hash = run(&["--engine-hash"]).stdout;
    run(&["sql", "rows"]);
    assert_eq!(fixture.runs(), (1, 1));
    run(&["owner", "stop"]);
    fs::copy(env!("CARGO_BIN_EXE_typeql-lsp"), &binary).unwrap();
    assert_ne!(old_hash, run(&["--engine-hash"]).stdout);
    run(&["sql", "rows"]);
    assert_eq!(fixture.runs(), (1, 1));
    run(&["sql", "rows"]);
    assert_eq!(fixture.runs(), (1, 1));
}
