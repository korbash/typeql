use super::lsp_binary::lsp_test_binary;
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
pub(super) const SOURCE: &str =
    "tq.use('demo')\nlocal value=tq.namespace('demo').Item.field\nlocal result=value\n";
pub(super) struct Lsp {
    pub(super) root: PathBuf,
    pub(super) target: Option<(PathBuf, usize, usize)>,
    child: Child,
    input: ChildStdin,
    replies: mpsc::Receiver<Value>,
    reader: Option<std::thread::JoinHandle<()>>,
    notifications: Vec<Value>,
}
impl Lsp {
    pub(super) fn new(delay: f64) -> Self {
        Self::policy(delay, false)
    }
    pub(super) fn policy(delay: f64, restricted: bool) -> Self {
        Self::configured(delay, restricted, false)
    }
    pub(super) fn configured(delay: f64, restricted: bool, dependency: bool) -> Self {
        Self::connect(Self::project(delay, dependency), restricted)
    }
    /// A client that discovers the local Explorer automatically.
    pub(super) fn explorer(autostart: bool) -> Self {
        Self::capabilities(Self::project(0.0, false), false, true, autostart)
    }
    fn project(delay: f64, dependency: bool) -> PathBuf {
        let root = std::env::temp_dir().join(format!("typeql-host-lsp-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("demo")).unwrap();
        let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap();
        fs::write(
            root.join("typeql.json"),
            json!({"library":sdk}).to_string(),
        )
        .unwrap();
        let source = model(delay, "String");
        let source = if dependency {
            fs::write(
                root.join("demo/types.lua"),
                "tq.namespace('type_fixture').field = function() return tq.String end",
            )
            .unwrap();
            format!(
                "local field_type=tq.use('type_fixture').field();{}",
                source.replace("tq.String", "field_type")
            )
        } else {
            source
        };
        fs::write(root.join("demo/model.lua"), source).unwrap();
        root
    }
    pub(super) fn connect(root: PathBuf, restricted: bool) -> Self {
        Self::capabilities(root, restricted, true, false)
    }
    fn capabilities(root: PathBuf, restricted: bool, pull: bool, autostart: bool) -> Self {
        // These scenarios include production request/cancellation deadlines.
        // `typeql-dev check` builds the matching release SDK before this suite.
        let binary = lsp_test_binary();
        let mut child = Command::new(binary)
            .arg("--stdio")
            .current_dir(&root)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env(
                "TYPEQL_EXPLORER_AUTOSTART",
                if autostart { "1" } else { "0" },
            )
            .envs(autostart.then(|| ("TYPEQL_SNOWFLAKE_OWNER", root.join("owner.json"))))
            .env_remove("TYPEQL_EXPLORER_URL")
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
    pub(super) fn send(&mut self, value: Value) {
        write_message(&mut self.input, &value).unwrap();
    }
    pub(super) fn response(&mut self, id: i64) -> Value {
        if let Some(index) = self
            .notifications
            .iter()
            .position(|value| value["id"] == id)
        {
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
    pub(super) fn uri(&self) -> String {
        file_uri(
            &self
                .target
                .as_ref()
                .map(|t| t.0.clone())
                .unwrap_or_else(|| self.root.join("view.lua")),
        )
    }
    pub(super) fn open(&mut self, source: &str) {
        fs::write(self.root.join("view.lua"), source).unwrap();
        self.send(json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":self.uri(),"text":source,"version":1}}}));
    }
    pub(super) fn change(&mut self, version: i64, source: &str) {
        self.send(json!({"method":"textDocument/didChange","params":{"textDocument":{"uri":self.uri(),"version":version},"contentChanges":[{"text":source}]}}));
    }
    /// Hover the declaration file's saved `Item.field` reference by default.
    pub(super) fn hover(&mut self, id: i64) {
        let (path, line, character) = self.target.clone().unwrap_or_else(|| {
            let path = self.root.join("demo/model.lua");
            let source = fs::read_to_string(&path).unwrap();
            let offset = source.rfind("ns.Item.field").unwrap() + 9;
            let line = source[..offset].matches('\n').count();
            let character = offset - source[..offset].rfind('\n').map_or(0, |i| i + 1);
            (path, line, character)
        });
        self.send(json!({"id":id,"method":"textDocument/hover","params":{"textDocument":{"uri":file_uri(&path)},"position":{"line":line,"character":character}}}));
    }
    pub(super) fn hover_ready(&mut self, id: i64) -> Value {
        self.hover(id);
        let reply = self.response(id);
        assert!(reply.get("error").is_none(), "{reply}");
        reply
    }
    pub(super) fn builds(&self) -> usize {
        crate::executions::module_executions(&self.root, "demo.model")
    }
    pub(super) fn stop(&mut self) {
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
/// `delay` keeps the build busy for about that many seconds or longer. Model
/// code has no clock (semantics §3.3): each round copies a megabyte in one Lua
/// instruction, far below the execution budget.
pub(super) fn model(delay: f64, dtype: &str) -> String {
    let delay = if delay == 0.0 {
        String::new()
    } else {
        let rounds = (delay * 300.0).ceil();
        format!("for i=1,{rounds} do local s=string.rep('x',1048576) end;")
    };
    format!("\ntq.use('demo')\n{delay}\nlocal ns=tq.namespace('demo');ns.Item=tq.dimension{{key=tq.Integer}}\nns.Item:with_namespace(ns):declare('field',tq.{dtype})\nlocal field=ns.Item.field\nreturn true\n")
}

pub(super) fn string_hover(reply: &Value) {
    assert!(
        reply["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains("String")),
        "{reply}"
    );
}
impl Lsp {
    pub(super) fn saved(&mut self, path: &str, source: &str) {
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
    pub(super) fn report(&mut self) -> Value {
        self.send(json!({"id":900,"method":"typeql/rebuildReport","params":{}}));
        let value = self.response(900);
        assert!(value.get("error").is_none(), "{value}");
        value["result"].clone()
    }
    pub(super) fn baseline() -> Self {
        let mut lsp = Self::new(0.);
        lsp.open(SOURCE);
        string_hover(&lsp.hover_ready(2));
        lsp
    }
    pub(super) fn cli(&self, command: &str) -> std::process::Output {
        Command::new(lsp_test_binary())
            .args(std::iter::once(command).chain((command == "sql").then_some("demo/model.lua")))
            .current_dir(&self.root)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_STORE_FILE")
            .output()
            .unwrap()
    }
}
