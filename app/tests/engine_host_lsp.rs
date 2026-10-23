//! End-to-end ownership and cancellation, through the actual stdio server.
use serde_json::{json, Value};
use std::{
    fs,
    io::BufReader,
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};
use typeql_lsp::{
    platform::file_uri,
    protocol::{read_message, write_message},
};
const SOURCE: &str =
    "local p=require('demo.model')()\nlocal value=p.Model.field\nlocal result=value\n";
struct Lsp {
    root: PathBuf,
    child: Child,
    input: ChildStdin,
    replies: mpsc::Receiver<Value>,
    reader: Option<std::thread::JoinHandle<()>>,
    notifications: Vec<Value>,
}
impl Lsp {
    fn new(delay: f64) -> Self {
        let root = std::env::temp_dir().join(format!("typeql-host-lsp-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("demo")).unwrap();
        let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap();
        fs::write(
            root.join("typeql.json"),
            json!({"library":sdk,"entrypoint":"demo.model"}).to_string(),
        )
        .unwrap();
        fs::write(root.join("demo/model.lua"), model(delay, "String")).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
            .arg("--stdio")
            .current_dir(&root)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_EXPLORER_AUTOSTART", "0")
            .env("TYPEQL_EDITOR_BRIDGE", "0")
            .env("TYPEQL_LSP_RESTRICT", "0")
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_STORE_FILE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (send, replies) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            while let Some(value) = read_message(&mut output).unwrap() {
                if send.send(value).is_err() {
                    break;
                }
            }
        });
        let mut lsp = Self {
            root,
            child,
            input,
            replies,
            reader: Some(reader),
            notifications: Vec::new(),
        };
        lsp.send(json!({"id":1,"method":"initialize","params":{"capabilities":{"window":{"workDoneProgress":true}}}}));
        lsp.response(1);
        lsp.send(json!({"method":"initialized","params":{}}));
        lsp
    }
    fn send(&mut self, value: Value) {
        write_message(&mut self.input, &value).unwrap();
    }
    fn response(&mut self, id: i64) -> Value {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let value = self
                .replies
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
            if value["id"] == id {
                return value;
            }
            if value["method"] == "window/workDoneProgress/create" {
                self.send(json!({"jsonrpc":"2.0","id":value["id"],"result":null}));
            }
            self.notifications.push(value);
        }
    }
    fn uri(&self) -> String {
        file_uri(&self.root.join("view.lua"))
    }
    fn open(&mut self, source: &str) {
        self.send(json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":self.uri(),"text":source,"version":1}}}));
    }
    fn change(&mut self, version: i64, source: &str) {
        self.send(json!({"method":"textDocument/didChange","params":{"textDocument":{"uri":self.uri(),"version":version},"contentChanges":[{"text":source}]}}));
    }
    fn hover(&mut self, id: i64, line: usize) {
        self.send(json!({"id":id,"method":"textDocument/hover","params":{"textDocument":{"uri":self.uri()},"position":{"line":line,"character":16}}}));
    }
    fn wait_file(&self, name: &str) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !matches!(fs::read(self.root.join(name)),Ok(bytes) if !bytes.is_empty()) {
            assert!(Instant::now() < deadline, "missing {name}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn builds(&self) -> usize {
        fs::read(self.root.join("builds")).unwrap_or_default().len()
    }
    fn stop(&mut self) {
        self.send(json!({"id":99,"method":"shutdown","params":null}));
        assert!(self.response(99).get("result").is_some());
        self.send(json!({"method":"exit"}));
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
impl Drop for Lsp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}
fn model(delay: f64, dtype: &str) -> String {
    format!("local tq=require('typeql');return function() local f=assert(io.open('builds','a'));f:write('x');f:close();local until_time=os.clock()+{delay};while os.clock()<until_time do end;local p=tq.project();return {{Model=p:dimension{{name='Item',identity=tq.Number,metrics={{field=tq.returns(tq.{dtype})}}}}}} end")
}
fn string_hover(reply: &Value) {
    assert!(
        reply["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains("String")),
        "{reply}"
    );
}
#[test]
fn builder_survives_cancel_and_unsaved_changes_and_commits_once() {
    let mut lsp = Lsp::new(0.6);
    lsp.open(SOURCE);
    lsp.hover(2, 2);
    lsp.wait_file("builds");
    lsp.send(json!({"method":"$/cancelRequest","params":{"id":2}}));
    assert_eq!(lsp.response(2)["error"]["code"], -32800);
    for version in 2..12 {
        lsp.change(version, &format!("{SOURCE}-- version {version}\n"));
    }
    lsp.hover(3, 2);
    string_hover(&lsp.response(3));
    assert_eq!(lsp.builds(), 1);
    lsp.hover(4, 2);
    string_hover(&lsp.response(4));
    assert_eq!(lsp.builds(), 1);
    assert!(lsp
        .notifications
        .iter()
        .any(|n| n.pointer("/params/value/kind") == Some(&json!("begin"))));
    assert!(lsp
        .notifications
        .iter()
        .any(|n| n.pointer("/params/value/kind") == Some(&json!("end"))));
    lsp.stop();
}
#[test]
fn saved_input_change_during_build_restarts_once_for_the_new_version() {
    let mut lsp = Lsp::new(1.0);
    lsp.wait_file("builds");
    let path = lsp.root.join("demo/model.lua");
    fs::write(&path, model(0.1, "Bool")).unwrap();
    lsp.send(
        json!({"method":"textDocument/didSave","params":{"textDocument":{"uri":file_uri(&path)}}}),
    );
    lsp.open(SOURCE);
    lsp.hover(2, 2);
    let reply = lsp.response(2);
    assert!(
        reply["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains("true")),
        "{reply}"
    );
    assert_eq!(lsp.builds(), 2);
    lsp.hover(3, 2);
    assert!(lsp.response(3).get("error").is_none());
    assert_eq!(lsp.builds(), 2);
    lsp.stop();
}
#[cfg(target_os = "linux")]
#[test]
fn cancellation_reaps_the_query_process_within_100ms_and_sigkill_keeps_saved_model() {
    let mut lsp = Lsp::new(0.0);
    lsp.open(SOURCE);
    lsp.hover(2, 2);
    string_hover(&lsp.response(2));
    let source=format!("local f=assert(io.open('query-pid','w'));local p=assert(io.open('/proc/self/stat'));f:write(p:read('*l'):match('^%d+'));p:close();f:close();while true do end\n{SOURCE}");
    lsp.change(2, &source);
    lsp.hover(3, 3);
    lsp.wait_file("query-pid");
    let pid: i32 = fs::read_to_string(lsp.root.join("query-pid"))
        .unwrap()
        .parse()
        .unwrap();
    let start = Instant::now();
    lsp.send(json!({"method":"$/cancelRequest","params":{"id":3}}));
    assert_eq!(lsp.response(3)["error"]["code"], -32800);
    while unsafe { libc::kill(pid, 0) } == 0 {
        assert!(
            start.elapsed() < Duration::from_millis(100),
            "worker outlived cancellation"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    fs::remove_file(lsp.root.join("query-pid")).unwrap();
    lsp.hover(4, 3);
    lsp.wait_file("query-pid");
    let pid: i32 = fs::read_to_string(lsp.root.join("query-pid"))
        .unwrap()
        .parse()
        .unwrap();
    unsafe {
        libc::kill(pid, libc::SIGKILL);
    }
    assert!(lsp.response(4).get("result").is_some());
    lsp.change(3, SOURCE);
    lsp.hover(5, 2);
    string_hover(&lsp.response(5));
    assert_eq!(lsp.builds(), 1);
    lsp.stop();
}
