//! Public SDK fixtures only: real owner, stdio adapter and canonical engine.
use serde_json::{json, Value};
use std::{
    fs,
    io::BufReader,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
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
            std::env::temp_dir().join(format!("typeql-responsiveness-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("lua/bench")).unwrap();
        let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        fs::write(
            root.join("typeql.json"),
            json!({"library":sdk,"entrypoint":"bench.project"}).to_string(),
        )
        .unwrap();
        Self(root)
    }
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"));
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
                "responsiveness failure logs retained at {}",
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
    output: mpsc::Receiver<Value>,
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
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let (send, output) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(Some(value)) = read_message(&mut reader) {
                if send.send(value).is_err() {
                    break;
                }
            }
        });
        let mut lsp = Self {
            child,
            input,
            output,
            next: 0,
        };
        lsp.request("initialize",json!({"capabilities":{"window":{"workDoneProgress":true},"textDocument":{"diagnostic":{}}}}),Duration::from_secs(1));
        lsp.notify("initialized", json!({}));
        lsp
    }
    fn notify(&mut self, method: &str, params: Value) {
        write_message(
            &mut self.input,
            &json!({"jsonrpc":"2.0","method":method,"params":params}),
        )
        .unwrap();
    }
    fn receive(&mut self, remaining: Duration) -> Value {
        let value = self
            .output
            .recv_timeout(remaining)
            .expect("stdio adapter missed its response deadline");
        if value["method"] == "window/workDoneProgress/create" {
            write_message(
                &mut self.input,
                &json!({"jsonrpc":"2.0","id":value["id"],"result":null}),
            )
            .unwrap();
        }
        value
    }
    fn request(&mut self, method: &str, params: Value, limit: Duration) -> Value {
        self.next += 1;
        let id = self.next;
        let deadline = Instant::now() + limit;
        write_message(
            &mut self.input,
            &json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
        )
        .unwrap();
        loop {
            let value = self.receive(deadline.saturating_duration_since(Instant::now()));
            if value["id"] == id {
                assert!(value.get("error").is_none(), "{value}");
                return value["result"].clone();
            }
        }
    }
    fn open(&mut self, path: &Path, source: &str) {
        self.notify("textDocument/didOpen",json!({"textDocument":{"uri":file_uri(path),"languageId":"lua","version":1,"text":source}}));
    }
    fn change(&mut self, path: &Path, source: &str, version: u64) {
        self.notify("textDocument/didChange",json!({"textDocument":{"uri":file_uri(path),"version":version},"contentChanges":[{"text":source}]}));
    }
    fn hover(&mut self, path: &Path, line: usize, character: usize, limit: Duration) -> Value {
        self.request("textDocument/hover",json!({"textDocument":{"uri":file_uri(path)},"position":{"line":line,"character":character}}),limit)
    }
    fn model_ready(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(900);
        loop {
            let value = self.receive(deadline.saturating_duration_since(Instant::now()));
            if value["method"] == "$/progress"
                && value["params"]["token"] == "typeql-model"
                && value["params"]["value"]["kind"] == "end"
            {
                assert!(value["params"]["value"]["message"].is_null(), "{value}");
                return;
            }
        }
    }
}
impl Drop for Lsp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
#[ignore = "isolated timing check: make responsiveness-check"]
fn cold_definition_does_not_wait_for_the_project_factory() {
    let fixture = Fixture::new();
    fs::write(
        fixture.0.join("lua/bench/project.lua"),
        "return function() while true do end end",
    )
    .unwrap();
    let mut lsp = Lsp::new(&fixture);
    let path = fixture.0.join("consumer.lua");
    lsp.open(&path, "local source=1\nlocal result=source\n");
    let started = Instant::now();
    let result = lsp.request(
        "textDocument/definition",
        json!({"textDocument":{"uri":file_uri(&path)},"position":{"line":1,"character":15}}),
        Duration::from_secs(1),
    );
    assert_eq!(result["range"]["start"]["line"], 0);
    assert_eq!(result["data"]["freshness"]["source"], "syntax");
    assert!(started.elapsed() < Duration::from_secs(1));
    eprintln!("responsiveness: cold definition {:?}", started.elapsed());
}

#[test]
#[ignore = "isolated timing check: make responsiveness-check"]
fn generated_large_model_serves_snapshots_during_edits_and_recalculation() {
    let fixture = Fixture::new();
    let count = std::env::var("TYPEQL_RESPONSIVENESS_MODULES")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(200);
    assert!((2..=1000).contains(&count));
    let mut bundle = String::from("return {\n");
    for i in 0..count {
        let dependency = if i > 0 {
            format!("local previous=require('bench.m{:03}')\n", i - 1)
        } else {
            String::new()
        };
        fs::write(fixture.0.join(format!("lua/bench/m{i:03}.lua")),format!("{dependency}local tq=require('typeql')\nreturn function(p)\n local fields={{}}\n for n=1,100 do fields['field'..n]=tq.returns(tq.String) end\n return p:dimension{{name='M{i:03}',identity=tq.Number,metrics=fields}}\nend\n")).unwrap();
        bundle += &format!("m{i:03}=require('bench.m{i:03}'),\n");
    }
    bundle += "}\n";
    fs::write(fixture.0.join("lua/bench/factories.lua"), bundle).unwrap();
    fs::write(fixture.0.join("lua/bench/project.lua"),"local tq=require('typeql')\nlocal factories=require('bench.factories')\nreturn function()\n local p=tq.project()\n local out={project=p}\n for name,build in pairs(factories) do out[name]=build(p) end\n return out\nend\n").unwrap();
    let mut lsp = Lsp::new(&fixture);
    let path = fixture.0.join("consumer.lua");
    let source =
        "local p=require('bench.project')()\nlocal value=p.m000.field1\nlocal result=value\n";
    fs::write(&path, source).unwrap();
    lsp.open(&path, source);
    lsp.model_ready();
    eprintln!("responsiveness: initial model published");
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let hover = lsp.hover(&path, 2, 15, Duration::from_secs(2));
        if hover["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains("String"))
        {
            break;
        }
        assert!(Instant::now() < deadline, "model did not become available");
        std::thread::sleep(Duration::from_millis(100));
    }
    let commented = format!("-- trivia only\n{source}");
    let started = Instant::now();
    lsp.change(&path, &commented, 2);
    let hover = lsp.hover(&path, 3, 15, Duration::from_millis(300));
    assert!(hover["contents"]["value"]
        .as_str()
        .unwrap()
        .contains("String"));
    assert!(started.elapsed() < Duration::from_millis(300));
    let trivia = started.elapsed();
    eprintln!("responsiveness: trivia hover {trivia:?}");
    let mut hover_max = Duration::ZERO;
    let module = fixture.0.join("lua/bench/m000.lua");
    let saved = fs::read_to_string(&module).unwrap();
    lsp.open(&module, &saved);
    for version in 2..=7 {
        let edited = saved.replace(
            "tq.String",
            if version % 2 == 0 {
                "tq.Number"
            } else {
                "tq.Bool"
            },
        );
        lsp.change(&module, &edited, version);
        let started = Instant::now();
        let hover = loop {
            let hover = lsp.hover(&path, 3, 15, Duration::from_secs(1));
            if hover["data"]["freshness"]["state"] == "current" {
                break hover;
            }
            assert!(
                started.elapsed() < Duration::from_secs(1),
                "no current hover after edit: {hover}"
            );
        };
        hover_max = hover_max.max(started.elapsed());
        assert_eq!(hover["data"]["freshness"]["state"], "current");
        assert!(
            hover["contents"]["value"]
                .as_str()
                .is_some_and(|s| s.contains(if version % 2 == 0 { "Number" } else { "not_()" })),
            "{hover}"
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }
    let started = Instant::now();
    let completion = lsp.request(
        "textDocument/completion",
        json!({"textDocument":{"uri":file_uri(&path)},"position":{"line":2,"character":19}}),
        Duration::from_secs(2),
    );
    let completion_time = started.elapsed();
    eprintln!("responsiveness: edit hovers {hover_max:?}; completion {completion_time:?}");
    assert!(completion["items"].is_array());
    let started = Instant::now();
    let definition = lsp.request(
        "textDocument/definition",
        json!({"textDocument":{"uri":file_uri(&path)},"position":{"line":3,"character":15}}),
        Duration::from_secs(2),
    );
    let definition_time = started.elapsed();
    assert!(definition.is_object() || definition.is_array());
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let hover = lsp.hover(&path, 3, 15, Duration::from_secs(2));
        if hover["contents"]["value"]
            .as_str()
            .is_some_and(|v| v.contains("`and_()`") && v.contains("`not_()`"))
            && hover["data"]["freshness"]["state"] == "current"
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the final unsaved edit was never published: {hover}"
        );
        std::thread::sleep(Duration::from_millis(300));
    }
    let host = typeql_lsp::engine_host::Host::start(
        typeql_lsp::workspace::Workspace::load(&fixture.0).unwrap(),
    )
    .unwrap();
    let stats = host.stats().unwrap();
    eprintln!("responsiveness: context layers {}", stats["contexts"]);
    eprintln!(
        "responsiveness: {count} modules, {} metric declarations; trivia={trivia:?}, hover_max={hover_max:?}, completion={completion_time:?}, definition={definition_time:?}; final unsaved edit current",
        count * 100,
    );
}

#[test]
#[ignore = "isolated timing check: make responsiveness-check"]
fn owner_reconnect_preserves_open_unsaved_texts_and_request_deadlines() {
    let fixture = Fixture::new();
    fs::write(
        fixture.0.join("lua/bench/project.lua"),
        "local tq=require('typeql');return function() return {project=tq.project()} end",
    )
    .unwrap();
    let path = fixture.0.join("draft.lua");
    fs::write(
        &path,
        "local tq=require('typeql')\nlocal value=tq.String\nlocal result=value\n",
    )
    .unwrap();
    let draft = "local tq=require('typeql')\nlocal value=tq.Bool\nlocal result=value\n";
    let mut lsp = Lsp::new(&fixture);
    lsp.open(&path, draft);
    lsp.model_ready();
    let await_draft = |lsp: &mut Lsp| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let hover = lsp.hover(&path, 2, 15, Duration::from_secs(2));
            if hover["contents"]["value"]
                .as_str()
                // Canonical hover keeps the local alias `value`. Its Bool
                // operations distinguish it from the saved String buffer.
                .is_some_and(|v| v.contains("`not_()`"))
                && hover["data"]["freshness"]["state"] == "current"
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "unsaved buffer was not restored: {hover}"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    await_draft(&mut lsp);
    assert!(fixture
        .command()
        .args(["owner", "stop"])
        .status()
        .unwrap()
        .success());
    // Every request, including those arriving during the connection handshake,
    // must finish within the ordinary interactive deadline.
    await_draft(&mut lsp);
}
