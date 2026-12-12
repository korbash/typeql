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

use super::lsp_binary::lsp_test_binary;

const MODEL: &str = "lua/demo/model.lua";

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("typeql persisted model {}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("lua/demo")).unwrap();
        let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        fs::write(
            root.join("typeql.json"),
            json!({"library":sdk}).to_string(),
        )
        .unwrap();
        fs::write(
            root.join("lua/demo/model.lua"),
            r#"

local ns=tq.namespace('core')
tq.use(ns)
ns.Item=tq.dimension()
local Item=ns.Item:with_namespace(ns)
Item:declare('id',tq.Number,{inverse=true})
Item:declare('field',tq.String)
local source=ns.Item:materialized_as{database='main',table='items'}
source.id=source.id;source.field=source.field
tq.namespace('dwh').ITEMS=source
ns.Item:require_storage{from={tq.namespace('dwh').ITEMS}}
local observed=Item.field
return Item
"#,
        )
        .unwrap();
        Self(root)
    }
    fn command(&self) -> Command {
        let mut command = Command::new(lsp_test_binary());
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
    fn runs(&self) -> usize {
        crate::executions::module_executions(&self.0, &typeql_protocol::lua::saved_module_name(MODEL))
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
        fs::write(path, source).unwrap();
        write_message(&mut self.input,&json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":file_uri(path),"languageId":"lua","version":1,"text":source}}})).unwrap();
    }
    fn hover(&mut self, path: &Path, line: usize, character: usize) -> String {
        let result=self.request("textDocument/hover",json!({"textDocument":{"uri":file_uri(path)},"position":{"line":line,"character":character}}));
        result["contents"]["value"]
            .as_str()
            .expect("hover markdown")
            .into()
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
    fs::write(fixture.0.join("lua/demo/model.lua"),"local ns=tq.namespace('owner');ns.Item=tq.dimension();ns.Item:with_namespace(ns):declare('field',tq.String);return true").unwrap();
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
    assert!(!fixture.0.join("builds").exists());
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
fn set_union_fact_identity_survives_saved_plan_and_result_restarts() {
    let fixture = Fixture::new();
    let model = fixture.0.join("lua/demo/model.lua");
    // Item is assembled from two parts; the raw part is listed twice and
    // read once.
    let source = fs::read_to_string(&model)
        .unwrap()
        .replace(
            "local source=ns.Item:materialized_as{database='main',table='items'}\nsource.id=source.id;source.field=source.field\ntq.namespace('dwh').ITEMS=source\nns.Item:require_storage{from={tq.namespace('dwh').ITEMS}}\n",
            "Item:declare('kind',tq.value(tq.String,'raw')|tq.value(tq.String,'keyed'))\nlocal dwh=tq.namespace('dwh')\nlocal raw=ns.Item:filter(ns.Item.kind:eq('raw')):materialized_as{database='main',table='raw_items'}\nraw.raw_id=raw.id;raw.raw_field=raw.field\ndwh.RAW=raw\nlocal source=ns.Item:filter(ns.Item.kind:eq('keyed')):materialized_as{database='main',table='items'}\nsource.id=source.id;source.field=source.field\ndwh.ITEMS=source\nns.Item:require_storage{from={dwh.RAW,dwh.RAW,dwh.ITEMS}}\n",
        );
    assert!(source.contains("dwh.RAW,dwh.RAW"));
    fs::write(&model, source).unwrap();
    let first = fixture.run(&["sql", MODEL]).stdout;
    let sql = String::from_utf8_lossy(&first);
    let shape = crate::declarations_api::sql_execution::profile(&sql);
    assert!(
        shape.occurrences("table:\"main\".\"items\"") > 0
            && shape.occurrences("table:\"main\".\"raw_items\"") > 0
            && shape.occurrences("column:field") > 0,
        "{sql}"
    );
    // The repeated part is one branch keyed by its stored identity: no
    // numbered row identity.
    assert_eq!(shape.occurrences("window:service"), 0, "{sql}");
    fixture.run(&["owner", "stop"]);
    assert_eq!(first, fixture.run(&["sql", MODEL]).stdout);
    assert_eq!(fixture.runs(), 1);
}

#[test]
fn default_disk_model_serves_cli_and_restarted_lsp_without_reexecuting_modules() {
    let fixture = Fixture::new();
    fixture.run(&["inspect", "core.Item", "--json"]);
    let sql = fixture.run(&["sql", MODEL]).stdout;
    assert!(String::from_utf8_lossy(&sql).contains("\"main\".\"items\""));
    assert!(fixture.0.join(".typeql/model.redb").is_file());
    assert_eq!(fixture.runs(), 1);
    let path = fixture.0.join("lua/demo/model.lua");
    let source = fs::read_to_string(&path).unwrap();
    let line = source
        .lines()
        .position(|line| line.contains("observed=Item.field"))
        .unwrap();
    let column = source
        .lines()
        .nth(line)
        .unwrap()
        .find("Item.field")
        .unwrap()
        + "Item.".len();
    let declaration_line = source
        .lines()
        .position(|line| line.contains("declare('field'"))
        .unwrap();
    for _ in 0..2 {
        fixture.run(&["owner", "stop"]);
        let mut lsp = Lsp::new(&fixture);
        lsp.open(&path, &source);
        assert!(lsp.hover(&path, line, column + 1).contains("String"));
        let completion=lsp.request("textDocument/completion",json!({"textDocument":{"uri":file_uri(&path)},"position":{"line":line,"character":column}}));
        assert!(
            completion["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["label"] == "field"),
            "{completion}"
        );
        let definition=lsp.request("textDocument/definition",json!({"textDocument":{"uri":file_uri(&path)},"position":{"line":line,"character":column+1}}));
        assert_eq!(definition["uri"], file_uri(&path), "{definition}");
        assert_eq!(
            definition["range"]["start"]["line"], declaration_line,
            "{definition}"
        );
        assert_eq!(sql, fixture.run(&["sql", MODEL]).stdout);
        assert_eq!(fixture.runs(), 1);
    }
}

#[test]
fn saved_source_changes_invalidate_the_persisted_model() {
    let fixture = Fixture::new();
    let before = fixture.run(&["sql", MODEL]).stdout;
    assert!(String::from_utf8_lossy(&before).contains("\"main\".\"items\""));
    let model = fixture.0.join("lua/demo/model.lua");
    let changed = fs::read_to_string(&model)
        .unwrap()
        .replace("tq.String", "tq.Number")
        .replace("table='items'", "table='updated_items'");
    let line = changed
        .lines()
        .position(|line| line.contains("observed=Item.field"))
        .unwrap();
    let column = changed
        .lines()
        .nth(line)
        .unwrap()
        .find("Item.field")
        .unwrap()
        + "Item.f".len();
    {
        let mut lsp = Lsp::new(&fixture);
        lsp.open(&model, &changed);
        assert!(lsp.hover(&model, line, column).contains("Number"));
    }
    let output = fixture.run(&["sql", MODEL]);
    let sql = String::from_utf8_lossy(&output.stdout);
    let shape = crate::declarations_api::sql_execution::profile(&sql);
    assert!(
        shape.occurrences("table:\"main\".\"updated_items\"") > 0
            && shape.occurrences("table:\"main\".\"items\"") == 0,
        "{sql}"
    );
    assert_eq!(fixture.runs(), 2);
}

#[test]
fn concurrent_cli_processes_share_one_completed_default_model() {
    let fixture = Fixture::new();
    let mut first = fixture
        .command()
        .args(["sql", MODEL])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut second = fixture
        .command()
        .args(["sql", MODEL])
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
    assert!(String::from_utf8_lossy(&first.stdout).contains("\"main\".\"items\""));
    assert_eq!(first.stdout, second.stdout);
    assert_eq!(fixture.runs(), 1);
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
        json!({"library":sdk}).to_string(),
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
    run(&["sql", MODEL]);
    assert_eq!(fixture.runs(), 1);
    run(&["owner", "stop"]);
    fs::copy(env!("CARGO_BIN_EXE_typeql-lsp"), &binary).unwrap();
    assert_ne!(old_hash, run(&["--engine-hash"]).stdout);
    run(&["sql", MODEL]);
    assert_eq!(fixture.runs(), 1);
    run(&["sql", MODEL]);
    assert_eq!(fixture.runs(), 1);
}

#[test]
fn utf8_comment_and_type_change_are_visible_on_the_same_owner() {
    let fixture = Fixture::new();
    let source = r#"
local p = tq.namespace("probe")
p.Row = tq.dimension()
local Row = p.Row:with_namespace(p)
--- baseline
Row:declare("a", tq.String)
Row:declare("b", tq.String)
Row:declare("c", tq.String)
return Row
"#;
    let path = fixture.0.join("lua/demo/model.lua");
    let inspect = || {
        let mut command = fixture.command();
        command.env("TYPEQL_STORE_FILE", ":memory:");
        let output = command
            .args(["inspect", "probe.Row", "--json"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        report["columns"]
            .as_array()
            .unwrap()
            .iter()
            .map(|column| (column["name"].clone(), column["type"]["name"].clone()))
            .collect::<Vec<_>>()
    };
    fs::write(&path, source).unwrap();
    assert_eq!(
        inspect(),
        [
            (json!("a"), json!("String")),
            (json!("b"), json!("String")),
            (json!("c"), json!("String"))
        ]
    );
    fs::write(
        &path,
        source
            .replace("--- baseline", "--- жжжжж")
            .replace("c\", tq.String", "c\", tq.Integer"),
    )
    .unwrap();
    assert_eq!(
        inspect(),
        [
            (json!("a"), json!("String")),
            (json!("b"), json!("String")),
            (json!("c"), json!("Integer"))
        ]
    );
}

#[test]
fn public_cli_uses_an_unrelated_project() {
    let fixture = Fixture::new();
    fs::write(
        fixture.0.join("project.lua"),
        "tq.use('core')\nreturn tq.namespace('core').Item\n",
    )
    .unwrap();
    let read = |args: &[&str]| String::from_utf8(fixture.run(args).stdout).unwrap();
    let doctor: Value = serde_json::from_str(&read(&["doctor"])).unwrap();
    assert_eq!(doctor["project"], json!(fixture.0));
    let inspected: Value =
        serde_json::from_str(&read(&["inspect", "core.Item", "--json"])).unwrap();
    assert_eq!(inspected["kind"], "dimension");
    assert!(inspected["columns"]
        .as_array()
        .unwrap()
        .iter()
        .any(|column| column["name"] == "field"));
    assert!(read(&["sql"]).contains("\"main\".\"items\""));
    fs::create_dir(fixture.0.join("spec")).unwrap();
    fs::write(
        fixture.0.join("spec/sample_spec.lua"),
        "describe('sample',function() it('works',function() assert(2+2==4) end) end)",
    )
    .unwrap();
    assert!(read(&["test"]).contains("\"tests\":1"));
    let obsolete = fixture
        .command()
        .args(["sql", "--shift", "-1"])
        .output()
        .unwrap();
    assert!(!obsolete.status.success());
    assert_eq!(
        String::from_utf8_lossy(&obsolete.stderr),
        "typeql-lsp: usage: typeql sql [FILE.lua] [--json|--explain] [--max-lag Nm|Nh]\n"
    );
}
