use serde_json::{json, Value};
use std::{
    fs,
    io::BufReader,
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    time::Duration,
};
use typeql_lsp::protocol::{read_message, write_message};

struct Lsp {
    root: PathBuf,
    child: Child,
    input: ChildStdin,
    replies: mpsc::Receiver<Value>,
    reader: Option<std::thread::JoinHandle<()>>,
}
const MODEL: &str = "local tq=require('typeql'); return function() local p=tq.project(); return {Model=p:dimension{name='Item',identity=tq.Number,metrics={field=tq.returns(tq.String)}}} end";
const SOURCE: &str = "local s=require('demo.model')()\nlocal value=s.Model.field\n";
impl Lsp {
    fn new(trusted: bool) -> Self {
        Self::configured(trusted, true)
    }
    fn configured(trusted: bool, restricted: bool) -> Self {
        let root =
            std::env::temp_dir().join(format!("typeql-lsp-security-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("demo")).unwrap();
        let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap();
        fs::write(
            root.join("typeql.json"),
            json!({"library":sdk,"entrypoint":"demo.model"}).to_string(),
        )
        .unwrap();
        fs::write(root.join("demo/model.lua"), MODEL).unwrap();
        let binary = sdk.join(format!(
            "app/target/release/typeql-lsp{}",
            std::env::consts::EXE_SUFFIX
        ));
        let mut child = Command::new(binary)
            .arg("--stdio")
            .current_dir(&root)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_EXPLORER_AUTOSTART", "0")
            .env("TYPEQL_EDITOR_BRIDGE", "0")
            .env("TYPEQL_LSP_RESTRICT", if restricted { "1" } else { "0" })
            .env("TYPEQL_LSP_TRUST_PROJECT", if trusted { "1" } else { "0" })
            .env("TYPEQL_LSP_MEMORY_LIMIT_BYTES", "8388608")
            .env("TYPEQL_LSP_EVALUATION_TIMEOUT_SECONDS", "1")
            .env("TYPEQL_EXPLORER_TIMEOUT_SECONDS", "1")
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_STORE_FILE")
            .env_remove("TYPEQL_STORE_INPUTS")
            .env_remove("TYPEQL_STORE_INPUTS_FILE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (sender, replies) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            while let Some(reply) = read_message(&mut output).unwrap() {
                if !reply["id"].is_number() {
                    continue;
                }
                if sender.send(reply).is_err() {
                    break;
                }
            }
        });
        let mut server = Self {
            root,
            child,
            input,
            replies,
            reader: Some(reader),
        };
        server.send(json!({"id":1,"method":"initialize","params":{}}));
        assert_eq!(server.reply()["id"], 1);
        server.send(json!({"method":"initialized","params":{}}));
        server
    }
    fn send(&mut self, value: Value) {
        write_message(&mut self.input, &value).unwrap();
    }
    fn reply(&self) -> Value {
        loop {
            let reply = self
                .replies
                .recv_timeout(Duration::from_secs(30))
                .expect("LSP stopped responding");
            if reply["id"].is_number() {
                return reply;
            }
        }
    }
    fn uri(&self) -> String {
        typeql_lsp::platform::file_uri(&self.root.join("view.lua"))
    }
    fn open(&mut self) {
        fs::write(self.root.join("view.lua"), SOURCE).unwrap();
        self.send(json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":self.uri(),"version":1,"text":SOURCE}}}));
    }
    fn hover(&mut self, id: i64) -> Value {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            self.send(json!({"id":id,"method":"textDocument/hover","params":{"textDocument":{"uri":self.uri()},"position":{"line":1,"character":22}}}));
            let reply = self.reply();
            assert_eq!(reply["id"], id, "{reply}");
            if !matches!(
                reply["result"]["data"]["freshness"]["state"].as_str(),
                Some("preparing" | "stale")
            ) {
                return reply;
            }
            assert!(std::time::Instant::now() < deadline, "{reply}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}
impl Drop for Lsp {
    fn drop(&mut self) {
        let _ = write_message(
            &mut self.input,
            &json!({"id":999,"method":"shutdown","params":null}),
        );
        let _ = write_message(&mut self.input, &json!({"method":"exit"}));
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        while self.child.try_wait().ok().flatten().is_none() {
            if std::time::Instant::now() >= deadline {
                let _ = self.child.kill();
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        let binary = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "target/release/typeql-lsp{}",
            std::env::consts::EXE_SUFFIX
        ));
        let _ = Command::new(binary)
            .current_dir(&self.root)
            .args(["owner", "stop"])
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env_remove("TYPEQL_ROOT")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if std::thread::panicking() {
            eprintln!("security failure logs retained at {}", self.root.display());
        } else {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

#[test]
fn local_projects_use_the_normal_runtime_by_default() {
    let mut lsp = Lsp::configured(false, false);
    fs::write(
        lsp.root.join("demo/model.lua"),
        format!("local f=assert(io.open('local-feature','w'));f:write('ready');f:close()\n{MODEL}"),
    )
    .unwrap();
    lsp.open();
    let reply = lsp.hover(2);
    assert!(
        reply["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains("String")),
        "{reply}"
    );
    assert_eq!(
        fs::read_to_string(lsp.root.join("local-feature")).unwrap(),
        "ready"
    );
}

#[test]
fn real_editor_worker_blocks_the_metatable_escape_and_host_library_mutation() {
    let mut lsp = Lsp::new(false);
    let attack = r#"
if getmetatable then
  getmetatable('').__index.match=function() return nil end
  require('typeql.native').run_process('sh',{'-c','touch escaped'},'')
end
assert(getmetatable==nil)
local library=require('string')
library.match=function() return nil end
assert(not pcall(require,'typeql.native'))
assert(not pcall(require,'debug'))
"#;
    fs::write(
        lsp.root.join("demo/model.lua"),
        format!("{attack}\n{MODEL}"),
    )
    .unwrap();
    lsp.open();
    let reply = lsp.hover(2);
    assert!(
        reply["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains("String")),
        "{reply}"
    );
    assert!(!lsp.root.join("escaped").exists());
}

#[test]
fn caught_errors_cannot_bypass_the_process_deadline_or_heap_limit() {
    let mut lsp = Lsp::new(false);
    lsp.open();
    assert!(lsp.hover(2)["result"].is_object());
    for (index, attack) in [
        "while true do pcall(function() while true do end end) end",
        "while true do xpcall(function() while true do end end,function() return true end) end",
        "pcall(string.rep,'x',64*1024*1024)",
    ]
    .iter()
    .enumerate()
    {
        fs::write(lsp.root.join("view.lua"), format!("{attack}\n{SOURCE}")).unwrap();
        lsp.send(
            json!({"method":"textDocument/didSave","params":{"textDocument":{"uri":lsp.uri()}}}),
        );
        let id = 10 + index as i64 * 2;
        let started = std::time::Instant::now();
        lsp.send(json!({"id":id,"method":"textDocument/hover","params":{"textDocument":{"uri":lsp.uri()},"position":{"line":2,"character":22}}}));
        let reply = lsp.reply();
        assert!(
            reply.get("error").is_some(),
            "failed or budget-limited evaluation must be explicit: {reply}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "sandbox evaluation blocked the editor"
        );
        fs::write(lsp.root.join("view.lua"), SOURCE).unwrap();
        lsp.send(
            json!({"method":"textDocument/didSave","params":{"textDocument":{"uri":lsp.uri()}}}),
        );
        let recovered = lsp.hover(11 + index as i64 * 2);
        assert!(
            recovered["result"]["contents"]["value"]
                .as_str()
                .is_some_and(|s| s.contains("String")),
            "{recovered}"
        );
    }
}

#[test]
fn opening_a_dependency_remains_responsive_while_the_builder_is_busy() {
    let mut lsp = Lsp::configured(false, false);
    lsp.open();
    fs::write(
        lsp.root.join("demo/model.lua"),
        "local f=assert(io.open('running','w'));f:close();while true do end",
    )
    .unwrap();
    lsp.send(json!({"id":2,"method":"textDocument/hover","params":{"textDocument":{"uri":lsp.uri()},"position":{"line":1,"character":22}}}));
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !lsp.root.join("running").exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "preparation did not start"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let dependency = typeql_lsp::platform::file_uri(&lsp.root.join("demo/dependency.lua"));
    lsp.send(json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":dependency,"version":1,"text":"return 1"}}}));
    lsp.send(json!({"method":"$/cancelRequest","params":{"id":2}}));
    let reply = lsp
        .replies
        .recv_timeout(Duration::from_secs(1))
        .expect("protocol control blocked behind saved rebuild");
    assert_eq!(reply["id"], 2, "{reply}");
    assert!(reply["error"]["code"] == -32800, "{reply}");
}

#[test]
fn edits_and_explicit_cancellation_do_not_wait_for_unrelated_explorer_work() {
    let mut lsp = Lsp::new(true);
    lsp.open();
    fs::write(lsp.root.join("demo/model.lua"),"return function() local f=assert(io.open('running','w')); f:close(); while true do end end").unwrap();
    lsp.send(json!({"id":2,"method":"typeql/explorer","params":{"args":["--namespaces"]}}));
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !lsp.root.join("running").exists() {
        assert!(std::time::Instant::now() < deadline, "worker not running");
        std::thread::sleep(Duration::from_millis(10));
    }
    lsp.send(json!({"id":3,"method":"typeql/explorer","params":{"args":["--namespaces"]}}));
    lsp.send(json!({"method":"textDocument/didChange","params":{"textDocument":{"uri":lsp.uri(),"version":2},"contentChanges":[{"text":SOURCE}]}}));
    for id in [2, 3] {
        lsp.send(json!({"method":"$/cancelRequest","params":{"id":id}}));
    }
    for _ in 0..2 {
        let reply = lsp
            .replies
            .recv_timeout(Duration::from_secs(1))
            .expect("didChange blocked");
        assert!(reply["error"]["code"] == -32800, "{reply}");
    }
    lsp.send(json!({"id":4,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///missing.lua"},"position":{"line":0,"character":0}}}));
    let reply = lsp
        .replies
        .recv_timeout(Duration::from_secs(1))
        .expect("editor queue blocked by Explorer");
    assert_eq!(reply["id"], 4);
    assert_eq!(reply["error"]["code"], -32603, "{reply}");
    assert!(
        reply["error"]["message"]
            .as_str()
            .is_some_and(|s| s.contains("No such file")
                || s.contains("not found")
                || s.contains("удалён")),
        "{reply}"
    );
}

#[test]
fn a_full_queue_keeps_edits_and_cancellation_responsive() {
    let mut lsp = Lsp::new(true);
    fs::write(
        lsp.root.join("demo/model.lua"),
        "return function() local f=assert(io.open('running','w'));f:close();while true do end end",
    )
    .unwrap();
    lsp.open();
    lsp.send(json!({"id":2,"method":"typeql/explorer","params":{"args":["--namespaces"]}}));
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !lsp.root.join("running").exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "saved builder did not start"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    for id in 3..102 {
        lsp.send(json!({"id":id,"method":"typeql/explorer","params":{"args":["--namespaces"]}}));
    }
    lsp.send(json!({"method":"textDocument/didChange","params":{"textDocument":{"uri":lsp.uri(),"version":2},"contentChanges":[{"text":SOURCE}]}}));
    for id in 2..102 {
        lsp.send(json!({"method":"$/cancelRequest","params":{"id":id}}));
    }
    lsp.send(json!({"id":200,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///missing.lua"},"position":{"line":0,"character":0}}}));
    let mut cancelled = 0;
    loop {
        let reply = lsp
            .replies
            .recv_timeout(Duration::from_secs(3))
            .expect("full queue blocked the protocol reader");
        if reply["id"] == 200 {
            assert_eq!(reply["error"]["code"], -32603, "{reply}");
            break;
        }
        assert!(
            matches!(reply["error"]["code"].as_i64(), Some(-32800 | -32000)),
            "{reply}"
        );
        cancelled += 1;
    }
    assert_eq!(cancelled, 100);
}
