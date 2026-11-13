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
    target: Option<(PathBuf, usize, usize)>,
    child: Child,
    input: ChildStdin,
    replies: mpsc::Receiver<Value>,
    reader: Option<std::thread::JoinHandle<()>>,
    notifications: Vec<Value>,
}
// Shared by several test binaries; each uses a subset of the helpers.
#[allow(dead_code)]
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
            target: None,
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
        if let Some(index) = self.notifications.iter().position(|value| value["id"] == id) {
            return self.notifications.remove(index);
        }
        let deadline = Instant::now() + Duration::from_secs(120);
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
        file_uri(
            &self
                .target
                .as_ref()
                .map(|t| t.0.clone())
                .unwrap_or_else(|| self.root.join("view.lua")),
        )
    }
    fn open(&mut self, source: &str) {
        fs::write(self.root.join("view.lua"), source).unwrap();
        self.send(json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":self.uri(),"text":source,"version":1}}}));
    }
    fn change(&mut self, version: i64, source: &str) {
        self.send(json!({"method":"textDocument/didChange","params":{"textDocument":{"uri":self.uri(),"version":version},"contentChanges":[{"text":source}]}}));
    }
    fn hover(&mut self, id: i64, line: usize) {
        let (line, character) = self
            .target
            .as_ref()
            .map(|t| (t.1, t.2))
            .unwrap_or((line, 16));
        self.send(json!({"id":id,"method":"textDocument/hover","params":{"textDocument":{"uri":self.uri()},"position":{"line":line,"character":character}}}));
    }
    fn hover_ready(&mut self, id: i64, line: usize) -> Value {
        self.hover(id, line);
        let reply = self.response(id);
        assert!(reply.get("error").is_none(), "{reply}");
        reply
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
    format!("local tq=require('typeql');\nreturn function()\nlocal f=assert(io.open('builds','a'));f:write('x');f:close();{delay}\nlocal p=tq.project();\nlocal Model=p:dimension{{name='Item',identity=tq.Number,metrics={{field=tq.returns(tq.{dtype})}}}}\nreturn {{project=p,Model=Model}}\nend\n")
}

fn string_hover(reply: &Value) {
    assert!(
        reply["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains("String")),
        "{reply}"
    );
}
// Shared by several test binaries; each uses a subset of the helpers.
#[allow(dead_code)]
impl Lsp {
    fn saved(&mut self, path: &str, source: &str) {
        fs::write(self.root.join(path), source).unwrap();
        let uri = file_uri(&self.root.join(path));
        self.send(json!({"method":"textDocument/didSave","params":{"textDocument":{"uri":uri}}}));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let value = self
                .replies
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("save acknowledgement");
            if value["method"] == "typeql/saved" && value["params"]["uri"] == uri {
                break;
            }
            self.notifications.push(value);
        }
    }
    fn report(&mut self) -> Value {
        self.send(json!({"id":900,"method":"typeql/rebuildReport","params":{}}));
        let value = self.response(900);
        assert!(value.get("error").is_none(), "{value}");
        value["result"].clone()
    }
    /// Queries must read the published revision; executing Lua for a query is
    /// counted debt (until steps 4-5) and must not happen in these scenarios.
    fn assert_no_lua_fallback(&mut self) {
        let report = self.report();
        assert_eq!(
            report["lua_fallbacks"], 0,
            "queries executed Lua: {}",
            report["lua_fallback_reasons"]
        );
    }
    fn baseline() -> Self {
        let mut lsp = Self::new(0.);
        lsp.open(SOURCE);
        lsp.target = Some((lsp.root.join("demo/model.lua"), 4, 8));
        string_hover(&lsp.hover_ready(2, 1));
        lsp
    }
    fn cli(&self, command: &str) -> std::process::Output {
        Command::new(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/release/typeql-lsp"),
        )
        .arg(command)
        .current_dir(&self.root)
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .env_remove("TYPEQL_ROOT")
        .env_remove("TYPEQL_STORE_FILE")
        .output()
        .unwrap()
    }
}
