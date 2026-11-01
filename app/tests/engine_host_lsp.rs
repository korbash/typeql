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
        Self::policy(delay, false)
    }
    fn policy(delay: f64, restricted: bool) -> Self {
        Self::configured(delay, restricted, false)
    }
    fn configured(delay: f64, restricted: bool, dependency: bool) -> Self {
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
        let source = model(delay, "String");
        let source = if dependency {
            fs::write(
                root.join("demo/types.lua"),
                "return require('typeql').String",
            )
            .unwrap();
            format!(
                "local field_type=require('demo.types');{}",
                source.replace("tq.returns(tq.String)", "tq.returns(field_type)")
            )
        } else {
            source
        };
        let source = if restricted {
            source.replace(
                "local f=assert(io.open('builds','a'));f:write('x');f:close();",
                "",
            )
        } else {
            source
        };
        fs::write(root.join("demo/model.lua"), source).unwrap();
        Self::connect(root, restricted)
    }
    fn connect(root: PathBuf, restricted: bool) -> Self {
        Self::capabilities(root, restricted, true)
    }
    fn capabilities(root: PathBuf, restricted: bool, pull: bool) -> Self {
        // These scenarios include production request/cancellation deadlines.
        // `typeql-dev check` builds the matching release SDK before this suite.
        let binary = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "target/release/typeql-lsp{}",
            std::env::consts::EXE_SUFFIX
        ));
        let mut child = Command::new(binary)
            .arg("--stdio")
            .current_dir(&root)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_EXPLORER_AUTOSTART", "0")
            .env("TYPEQL_EDITOR_BRIDGE", "0")
            .env("TYPEQL_LSP_RESTRICT", if restricted { "1" } else { "0" })
            .env("TYPEQL_LSP_EVALUATION_TIMEOUT_SECONDS", "1")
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
        let mut capabilities = json!({"window":{"workDoneProgress":true}});
        if pull {
            capabilities["textDocument"] = json!({"diagnostic":{}});
        }
        lsp.send(json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"same-client"},"capabilities":capabilities}}));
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
    fn diagnostic_notification(&mut self, version: i64, has_errors: bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.notifications.iter().any(|event| {
            event["method"] == "textDocument/publishDiagnostics"
                && event["params"]["uri"] == self.uri()
                && event["params"]["version"] == version
                && event["params"]["diagnostics"]
                    .as_array()
                    .is_some_and(|items| !items.is_empty() == has_errors)
        }) {
            let message = self
                .replies
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("current push diagnostic did not arrive");
            self.notifications.push(message);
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
    fn hover_ready(&mut self, id: i64, line: usize) -> Value {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            self.hover(id, line);
            let reply = self.response(id);
            let freshness = reply["result"]["data"]["freshness"]["state"].as_str();
            if reply.get("error").is_some() || !matches!(freshness, Some("preparing" | "stale")) {
                return reply;
            }
            assert!(
                Instant::now() < deadline,
                "hover never became current: {reply}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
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
        // These services belong to a unique test directory, not to a user's IDE.
        // Do not leave warm owners or a deliberately slow test factory behind.
        #[cfg(target_os = "linux")]
        if let Ok(bytes) = fs::read(self.root.join(".typeql/workspace-owner.json")) {
            if let Ok(metadata) = serde_json::from_slice::<Value>(&bytes) {
                if let Some(pid) = metadata["pid"].as_u64() {
                    let process = PathBuf::from(format!("/proc/{pid}"));
                    if fs::read_link(process.join("cwd")).ok() == self.root.canonicalize().ok()
                        && fs::read(process.join("cmdline")).is_ok_and(|args| {
                            args.windows(b"--workspace-owner".len())
                                .any(|arg| arg == b"--workspace-owner")
                        })
                    {
                        unsafe {
                            libc::kill(pid as i32, libc::SIGTERM);
                        }
                    }
                }
            }
        }
        if std::thread::panicking() {
            eprintln!("LSP failure logs retained at {}", self.root.display());
        } else {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}
fn model(delay: f64, dtype: &str) -> String {
    let delay = if delay == 0.0 {
        String::new()
    } else {
        format!("local until_time=os.clock()+{delay};while os.clock()<until_time do end;")
    };
    format!("local tq=require('typeql');return function() local f=assert(io.open('builds','a'));f:write('x');f:close();{delay}local p=tq.project();return {{Model=p:dimension{{name='Item',identity=tq.Number,metrics={{field=tq.returns(tq.{dtype})}}}}}} end")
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
    let mut lsp = Lsp::new(0.0);
    lsp.open(SOURCE);
    lsp.wait_file("builds");
    lsp.hover(2, 2);
    lsp.send(json!({"method":"$/cancelRequest","params":{"id":2}}));
    let reply = lsp.response(2);
    assert!(
        reply["error"]["code"] == -32800
            || reply["result"]["data"]["freshness"]["state"] == "preparing",
        "{reply}"
    );
    for version in 2..12 {
        lsp.change(version, &format!("{SOURCE}-- version {version}\n"));
    }
    string_hover(&lsp.hover_ready(3, 2));
    assert_eq!(lsp.builds(), 1);
    string_hover(&lsp.hover_ready(4, 2));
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
    fs::write(&path, model(0.0, "Bool")).unwrap();
    lsp.send(
        json!({"method":"textDocument/didSave","params":{"textDocument":{"uri":file_uri(&path)}}}),
    );
    lsp.open(SOURCE);
    let reply = lsp.hover_ready(2, 2);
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
fn edits_reap_background_work_within_100ms_and_sigkill_keeps_saved_model() {
    let mut lsp = Lsp::new(0.0);
    lsp.open(SOURCE);
    string_hover(&lsp.hover_ready(2, 2));
    let source=format!("local f=assert(io.open('query-pid','w'));local p=assert(io.open('/proc/self/stat'));f:write(p:read('*l'):match('^%d+'));p:close();f:close();while true do end\n{SOURCE}");
    lsp.change(2, &source);
    lsp.wait_file("query-pid");
    let pid: i32 = fs::read_to_string(lsp.root.join("query-pid"))
        .unwrap()
        .parse()
        .unwrap();
    lsp.hover(3, 3);
    let pending = lsp.response(3);
    assert_eq!(
        pending["result"]["data"]["freshness"]["state"], "preparing",
        "{pending}"
    );
    let start = Instant::now();
    lsp.change(3, SOURCE);
    while unsafe { libc::kill(pid, 0) } == 0 {
        assert!(
            start.elapsed() < Duration::from_millis(100),
            "worker outlived the change signal"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    string_hover(&lsp.hover_ready(4, 2));
    fs::remove_file(lsp.root.join("query-pid")).unwrap();
    lsp.change(4, &source);
    lsp.wait_file("query-pid");
    let pid: i32 = fs::read_to_string(lsp.root.join("query-pid"))
        .unwrap()
        .parse()
        .unwrap();
    unsafe {
        libc::kill(pid, libc::SIGKILL);
    }
    lsp.hover(5, 3);
    let killed = lsp.response(5);
    assert_eq!(
        killed["result"]["data"]["freshness"]["state"], "preparing",
        "{killed}"
    );
    lsp.change(5, SOURCE);
    string_hover(&lsp.hover_ready(6, 2));
    assert_eq!(lsp.builds(), 1);
    lsp.stop();
}

#[test]
fn restricted_query_deadline_does_not_limit_the_saved_builder() {
    let started = Instant::now();
    let mut lsp = Lsp::policy(1.5, true);
    lsp.open(SOURCE);
    lsp.hover(2, 2);
    let _ = lsp.response(2);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(end) = lsp.notifications.iter().find(|message| {
            message["params"]["token"] == "typeql-model"
                && message["params"]["value"]["kind"] == "end"
        }) {
            assert!(end["params"]["value"]["message"].is_null(), "{end}");
            break;
        }
        let message = lsp
            .replies
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("saved builder did not complete");
        if message["method"] == "window/workDoneProgress/create" {
            lsp.send(json!({"jsonrpc":"2.0","id":message["id"],"result":null}));
        }
        lsp.notifications.push(message);
    }
    assert!(started.elapsed() >= Duration::from_millis(1400));
    lsp.stop();
}
#[test]
fn shutdown_of_one_client_preserves_the_owner_and_other_client() {
    let mut lsp = Lsp::new(0.0);
    lsp.wait_file("builds");
    let root = lsp.root.clone();
    let mut second = Lsp::connect(root.clone(), false);
    let start = Instant::now();
    lsp.stop();
    assert!(start.elapsed() < Duration::from_secs(2));
    second.open(SOURCE);
    string_hover(&second.hover_ready(2, 2));
    assert_eq!(
        second.builds(),
        1,
        "second connection reuses the owner's build"
    );
    second.stop();
}

#[test]
fn a_dependency_discovered_during_build_keeps_its_prebuild_input_version() {
    let mut lsp = Lsp::configured(0.0, false, true);
    lsp.wait_file("builds");
    let path = lsp.root.join("demo/types.lua");
    fs::write(&path, "return require('typeql').Bool").unwrap();
    lsp.open(SOURCE);
    let reply = lsp.hover_ready(2, 2);
    assert!(
        reply["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains("true")),
        "{reply}"
    );
    assert_eq!(lsp.builds(), 2);
    lsp.stop();
}

#[test]
fn closing_a_buffer_removes_its_snapshot_and_preserves_the_saved_model() {
    let mut lsp = Lsp::new(0.0);
    lsp.open(SOURCE);
    string_hover(&lsp.hover_ready(2, 2));
    let draft = SOURCE.replace("p.Model.field", "p.Model.field:eq('x')");
    lsp.change(2, &draft);
    let reply = lsp.hover_ready(3, 2);
    assert!(
        reply["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains("true")),
        "{reply}"
    );
    let directory = lsp.root.join(".typeql/overlays");
    assert!(
        fs::read_dir(&directory).map_or(true, |mut entries| entries.next().is_none()),
        "unsaved contexts must not create database copies"
    );
    lsp.send(json!({"method":"textDocument/didClose","params":{"textDocument":{"uri":lsp.uri()}}}));
    lsp.open(SOURCE);
    string_hover(&lsp.hover_ready(4, 2));
    assert_eq!(lsp.builds(), 1);
    lsp.stop();
}

#[test]
fn pull_diagnostics_are_scoped_to_connection_and_all_inputs() {
    let mut first = Lsp::new(0.0);
    first.open(SOURCE);
    let diagnostic = |lsp: &mut Lsp, id: i64, previous: Value| {
        let mut report = Value::Null;
        for _ in 0..5 {
            lsp.send(json!({"id":id,"method":"textDocument/diagnostic","params":{"textDocument":{"uri":lsp.uri()},"previousResultId":previous}}));
            report = lsp.response(id);
            if report["error"]["code"] != -32802 {
                return report;
            }
            assert_eq!(report["error"]["data"]["retriggerRequest"], true);
        }
        report
    };
    let report = diagnostic(&mut first, 2, Value::Null);
    assert_eq!(report["result"]["items"], json!([]), "{report}");
    let id = report["result"]["resultId"].clone();
    assert_eq!(
        diagnostic(&mut first, 3, id.clone())["result"]["kind"],
        "unchanged"
    );
    let mut second = Lsp::connect(first.root.clone(), false);
    second.open(SOURCE);
    assert_eq!(
        diagnostic(&mut second, 2, id.clone())["result"]["kind"],
        "full"
    );
    fs::write(first.root.join("demo/model.lua"), model(0.0, "Bool")).unwrap();
    let changed = diagnostic(&mut first, 4, id.clone());
    assert_eq!(changed["result"]["kind"], "full", "{changed}");
    assert_ne!(changed["result"]["resultId"], id);
    first.change(2, "local broken = )");
    let broken = diagnostic(&mut first, 5, Value::Null);
    assert!(
        !broken["result"]["items"].as_array().unwrap().is_empty(),
        "{broken}"
    );
    first.change(3, "error('semantic draft failure')");
    let semantic = diagnostic(&mut first, 6, broken["result"]["resultId"].clone());
    assert_eq!(semantic["result"]["kind"], "full", "{semantic}");
    assert!(
        semantic["result"]["items"]
            .to_string()
            .contains("semantic draft failure"),
        "{semantic}"
    );
    first.stop();
    second.stop();
}

#[test]
fn shutdown_of_an_idle_builder_cannot_lose_an_input_notification() {
    for _ in 0..5 {
        let mut lsp = Lsp::new(0.0);
        lsp.open(SOURCE);
        string_hover(&lsp.hover_ready(2, 2));
        lsp.send(json!({"method":"textDocument/didSave","params":{"textDocument":{"uri":file_uri(&lsp.root.join("demo/model.lua"))}}}));
        let started = Instant::now();
        lsp.stop();
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}

#[test]
fn two_clients_keep_drafts_and_partial_saves_isolated_through_deleted_inputs() {
    let mut first = Lsp::new(0.0);
    let mut second = Lsp::connect(first.root.clone(), false);
    first.open(SOURCE);
    second.open(SOURCE);
    string_hover(&first.hover_ready(2, 2));
    let uri = file_uri(&first.root.join("demo/model.lua"));
    let draft = model(0.0, "Bool");
    first.send(json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"text":draft,"version":1}}}));
    let boolean = first.hover_ready(3, 2);
    assert!(
        boolean["result"]["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("and_()"),
        "{boolean}"
    );
    string_hover(&second.hover_ready(2, 2));
    // Saving an unrelated consumer cannot publish an unsaved dependency.
    fs::write(first.root.join("view.lua"), SOURCE).unwrap();
    string_hover(&second.hover_ready(3, 2));
    // The owner of an open file keeps it after an external deletion.
    fs::remove_file(first.root.join("demo/model.lua")).unwrap();
    first.send(json!({"method":"workspace/didDeleteFiles","params":{"files":[{"uri":uri}]}}));
    let retained = first.hover_ready(4, 2);
    assert!(
        retained["result"]["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("and_()"),
        "{retained}"
    );
    second.send(json!({"id":4,"method":"textDocument/diagnostic","params":{"textDocument":{"uri":second.uri()}}}));
    let missing = second.response(4);
    assert!(
        !missing["result"]["items"].as_array().unwrap().is_empty(),
        "{missing}"
    );
    first.send(json!({"method":"textDocument/didClose","params":{"textDocument":{"uri":uri}}}));
    first.send(json!({"id":5,"method":"textDocument/diagnostic","params":{"textDocument":{"uri":first.uri()}}}));
    assert!(!first.response(5)["result"]["items"]
        .as_array()
        .unwrap()
        .is_empty());
    fs::write(first.root.join("demo/model.lua"), model(0.0, "String")).unwrap();
    string_hover(&second.hover_ready(5, 2));
    first.stop();
    second.stop();
}

#[cfg(unix)]
#[test]
fn root_alias_reuses_owner_and_incompatible_peer_cannot_stop_it() {
    use std::os::unix::net::UnixStream;
    let mut first = Lsp::new(0.0);
    first.open(SOURCE);
    string_hover(&first.hover_ready(2, 2));
    let metadata = || {
        serde_json::from_slice::<Value>(
            &fs::read(first.root.join(".typeql/workspace-owner.json")).unwrap(),
        )
        .unwrap()
    };
    let original = metadata();
    let alias = std::env::temp_dir().join(format!("typeql-owner-alias-{}", uuid::Uuid::new_v4()));
    std::os::unix::fs::symlink(&first.root, &alias).unwrap();
    let mut second = Lsp::connect(alias, false);
    second.open(SOURCE);
    string_hover(&second.hover_ready(2, 2));
    assert_eq!(metadata()["pid"], original["pid"]);
    let mut socket = UnixStream::connect(original["address"].as_str().unwrap()).unwrap();
    write_message(
        &mut socket,
        &json!({"token":original["token"],"compatibility":["unsupported"],"method":"hold"}),
    )
    .unwrap();
    let rejection = read_message(&mut BufReader::new(socket)).unwrap().unwrap();
    assert!(rejection["error"]
        .as_str()
        .unwrap()
        .contains("Incompatible"));
    string_hover(&first.hover_ready(3, 2));
    first.stop();
    second.stop();
}

#[cfg(unix)]
#[test]
fn owner_crash_reconnects_and_resynchronizes_the_open_client() {
    let mut lsp = Lsp::new(0.0);
    let draft = SOURCE.replace("p.Model.field", "p.Model.field:eq('x')");
    lsp.open(&draft);
    let before = lsp.hover_ready(2, 2);
    assert!(
        before["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains("`and_()`") && s.contains("`not_()`")),
        "{before}"
    );
    for id in 3..=5 {
        let metadata: Value = serde_json::from_slice(
            &fs::read(lsp.root.join(".typeql/workspace-owner.json")).unwrap(),
        )
        .unwrap();
        unsafe {
            assert_eq!(
                libc::kill(metadata["pid"].as_i64().unwrap() as i32, libc::SIGKILL),
                0
            );
        }
        std::thread::sleep(Duration::from_millis(50));
        let after = lsp.hover_ready(id, 2);
        // Native and Lua presentation paths may attach optional Explorer links.
        // Reconnection must preserve the complete semantic documentation.
        let semantic = |contents: &Value| {
            let mut contents = contents.clone();
            if let Some(text) = contents["value"].as_str() {
                let text = text
                    .lines()
                    .filter(|line| {
                        !line.starts_with("[Исследовать dimension или метрику в вебе")
                            && !line.starts_with("[Открыть SQL и результат")
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                contents["value"] = json!(text.trim_end());
            }
            contents
        };
        assert_eq!(
            semantic(&after["result"]["contents"]),
            semantic(&before["result"]["contents"])
        );
    }
    lsp.stop();
}

#[test]
fn push_fallback_rejects_old_document_versions_and_clears_diagnostics() {
    let mut original = Lsp::new(0.0);
    let mut lsp = Lsp::capabilities(original.root.clone(), false, false);
    lsp.open("local invalid = )");
    lsp.hover(2, 0);
    lsp.response(2);
    // Push diagnostics may follow the interactive answer; they must still
    // eventually publish the current version after being preempted.
    lsp.diagnostic_notification(1, true);
    lsp.change(2, SOURCE);
    lsp.change(1, "local invalid = )");
    string_hover(&lsp.hover_ready(3, 2));
    lsp.diagnostic_notification(2, false);
    lsp.stop();
    original.stop();
}

#[test]
fn invalid_cold_definition_is_a_request_error_and_the_server_keeps_serving() {
    let mut lsp = Lsp::new(30.0);
    lsp.wait_file("builds");
    lsp.open("local value=1\nreturn value\n");
    for (id, position) in [
        (2, json!({"line":100,"character":0})),
        (3, json!({"line":0,"character":100})),
    ] {
        lsp.send(json!({"id":id,"method":"textDocument/definition","params":{"textDocument":{"uri":lsp.uri()},"position":position}}));
        let reply = lsp.response(id);
        assert_eq!(reply["error"]["code"], -32602, "{reply}");
    }
    lsp.send(json!({"id":4,"method":"textDocument/definition","params":{"textDocument":{"uri":lsp.uri()},"position":{"line":1,"character":9}}}));
    let reply = lsp.response(4);
    assert_eq!(reply["result"]["range"]["start"]["line"], 0, "{reply}");
    lsp.stop();
}

#[test]
fn a_closed_dependency_changed_on_disk_recalculates_without_reopening() {
    let mut lsp = Lsp::configured(0.0, false, true);
    lsp.open(SOURCE);
    string_hover(&lsp.hover_ready(2, 2));
    let path = lsp.root.join("demo/types.lua");
    let uri = file_uri(&path);
    lsp.send(json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"version":1,"text":fs::read_to_string(&path).unwrap()}}}));
    lsp.send(json!({"method":"textDocument/didClose","params":{"textDocument":{"uri":uri}}}));
    fs::write(&path, "return require('typeql').Number").unwrap();
    lsp.send(json!({"method":"workspace/didChangeWatchedFiles","params":{"changes":[{"uri":uri,"type":2}]}}));
    // Watched-file notifications start asynchronous work. Wait for its new
    // result, rather than treating the preceding publication as completion.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let response = lsp.hover_ready(3, 2);
        if response["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|text| text.contains("Number"))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the closed dependency never recalculated: {response}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    // Reading a common snapshot alone is insufficient: the private queue must
    // also finish a diagnostic command without reopening the closed buffer.
    loop {
        lsp.send(json!({"id":4,"method":"textDocument/diagnostic","params":{"textDocument":{"uri":lsp.uri()}}}));
        let response = lsp.response(4);
        if response["error"]["code"] == -32802 {
            assert!(
                Instant::now() < deadline,
                "private context never became ready: {response}"
            );
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        assert_eq!(response["result"]["items"], json!([]), "{response}");
        break;
    }
    lsp.stop();
}

#[test]
fn push_diagnostics_move_after_a_comment_edit() {
    let mut original = Lsp::new(0.0);
    original.open(SOURCE);
    string_hover(&original.hover_ready(2, 2));
    let mut lsp = Lsp::capabilities(original.root.clone(), false, false);
    let source = "local value=)\nreturn value\n";
    lsp.open(source);
    lsp.diagnostic_notification(1, true);
    let previous = lsp
        .notifications
        .iter()
        .rev()
        .find(|e| e["method"] == "textDocument/publishDiagnostics" && e["params"]["version"] == 1)
        .unwrap()["params"]["diagnostics"]
        .clone();
    lsp.change(2, &format!("-- comment\n{source}"));
    lsp.diagnostic_notification(2, true);
    let current = &lsp
        .notifications
        .iter()
        .rev()
        .find(|e| e["method"] == "textDocument/publishDiagnostics" && e["params"]["version"] == 2)
        .unwrap()["params"]["diagnostics"];
    assert_eq!(current[0]["message"], previous[0]["message"]);
    assert_eq!(
        current[0]["range"]["start"]["line"].as_u64(),
        previous[0]["range"]["start"]["line"]
            .as_u64()
            .map(|line| line + 1)
    );
    assert_eq!(
        original.builds(),
        1,
        "a comment edit must not rebuild the saved factory"
    );
    lsp.stop();
    original.stop();
}

#[test]
fn independent_modules_progress_and_cyclic_imports_finish_with_diagnostics() {
    let mut lsp = Lsp::new(0.0);
    lsp.open(SOURCE);
    string_hover(&lsp.hover_ready(2, 2));
    fs::write(lsp.root.join("demo/model.lua"), "error('broken project')").unwrap();
    let independent = "local tq=require('typeql')\nlocal value=tq.String\nlocal result=value\n";
    lsp.change(2, independent);
    let hover = lsp.hover_ready(3, 2);
    assert!(
        hover["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|markdown| markdown.contains("substring()")),
        "{hover}"
    );
    fs::write(lsp.root.join("cycle_a.lua"), "return require('cycle_b')").unwrap();
    fs::write(lsp.root.join("cycle_b.lua"), "return require('cycle_a')").unwrap();
    lsp.change(3, "local value=require('cycle_a')\n");
    let started = Instant::now();
    let mut report = Value::Null;
    for id in 4..9 {
        lsp.send(json!({"id":id,"method":"textDocument/diagnostic","params":{"textDocument":{"uri":lsp.uri()}}}));
        report = lsp.response(id);
        if report["error"]["code"] != -32802 {
            break;
        }
        assert_eq!(report["error"]["data"]["retriggerRequest"], true);
    }
    assert!(started.elapsed() < Duration::from_secs(15));
    assert!(
        report["result"]["items"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["message"]
                .as_str()
                .is_some_and(|message| message.contains("cyclic")))),
        "{report}"
    );
    lsp.stop();
}

#[test]
fn independent_unsaved_document_waits_for_the_base_without_blocking_reads() {
    let mut lsp = Lsp::new(3.0);
    lsp.wait_file("builds");
    let source = "local tq=require('typeql')\nlocal value=tq.String\nlocal result=value\n";
    let started = Instant::now();
    lsp.open(source);
    lsp.hover(2, 2);
    let preparing = lsp.response(2);
    assert_eq!(
        preparing["result"]["data"]["freshness"]["state"], "preparing",
        "{preparing}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "reading flags blocked on the saved builder"
    );
    let response = lsp.hover_ready(3, 2);
    assert!(
        response["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|value| value.contains("substring()")),
        "{response}"
    );
    assert!(
        started.elapsed() >= Duration::from_secs(2),
        "the context computed its own cold base"
    );
    assert_eq!(lsp.builds(), 1);
    lsp.send(json!({"id":4,"method":"textDocument/diagnostic","params":{"textDocument":{"uri":lsp.uri()}}}));
    let report = lsp.response(4);
    assert_eq!(report["result"]["items"], json!([]), "{report}");
    lsp.stop();
}
