//! Production owner transport, lifecycle and failed rebuilds, across real processes.
use super::lsp_binary::lsp_test_binary;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};
use typeql_lsp::{workspace::Workspace, workspace_owner::Client};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("typeql-owner-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("lua/demo")).unwrap();
        let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        fs::write(
            root.join("typeql.json"),
            json!({"library":sdk,"entrypoint":"demo.model"}).to_string(),
        )
        .unwrap();
        fs::write(
            root.join("lua/demo/model.lua"),
            "local tq=require('typeql');tq.namespace('owner');return true",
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
            .env("TYPEQL_TEST_UNRELATED_SECRET", "must-not-reach-owner")
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_STORE_FILE")
            .env_remove("TYPEQL_STORE_INPUTS")
            .env_remove("TYPEQL_INPUT_PROVIDER");
        command
    }
    fn run(&self, args: &[&str]) -> Output {
        let mut child = self
            .command()
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(25);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() > deadline {
                let _ = child.kill();
                panic!("Owner command timed out: {args:?}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut result = child.wait_with_output().unwrap();
        if args == ["--web-start"] && result.status.success() {
            let mut data: Value = serde_json::from_slice(&result.stdout).unwrap();
            data["url"] = data["origin"].clone();
            result.stdout = serde_json::to_vec(&data).unwrap();
        }
        result
    }
    fn success(&self, args: &[&str]) -> Output {
        let result = self.run(args);
        assert!(
            result.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        result
    }
    fn info(&self) -> Value {
        serde_json::from_slice(&fs::read(self.0.join(".typeql/workspace-owner.json")).unwrap())
            .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.run(&["owner", "stop"]);
        if std::thread::panicking() {
            eprintln!("owner failure logs retained at {}", self.0.display());
        } else {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

fn explorer_is_running(url: &str, pid: &Value) -> bool {
    // A different workspace can bind the same port as soon as this owner exits.
    reqwest::blocking::get(format!("{url}/api/health"))
        .and_then(|health| health.json::<Value>())
        .is_ok_and(|health| &health["pid"] == pid)
}

#[test]
fn explorer_is_owned_and_stop_closes_http_and_all_client_sessions() {
    let fixture = Fixture::new();
    let first: Value = serde_json::from_slice(&fixture.success(&["--web-start"]).stdout).unwrap();
    let second: Value = serde_json::from_slice(&fixture.success(&["--web-start"]).stdout).unwrap();
    assert_eq!(first, second);
    let url = first["url"].as_str().unwrap();
    let pid = &fixture.info()["pid"];
    assert!(explorer_is_running(url, pid));
    let client = Client::connect(&Workspace::load(&fixture.0).unwrap()).unwrap();
    fixture.success(&["owner", "stop"]);
    assert!(!client.is_alive());
    assert!(!explorer_is_running(url, pid));
    assert!(!fixture.0.join(".typeql/workspace-owner.json").exists());
    // The database lock has actually been released, so the next generation works.
    fixture.success(&["--web-start"]);
    fixture.success(&["owner", "stop"]);
}

#[test]
fn knowing_the_http_port_does_not_grant_workspace_access() {
    let fixture = Fixture::new();
    let launch: Value = serde_json::from_slice(&fixture.success(&["--web-start"]).stdout).unwrap();
    let origin = launch["url"].as_str().unwrap();
    let anonymous = reqwest::blocking::Client::new();
    for path in ["/api/session", "/api/code/files"] {
        assert_eq!(
            anonymous
                .get(format!("{origin}{path}"))
                .send()
                .unwrap()
                .status(),
            403
        );
    }
    let source =
        "local f=assert(io.open('unauthorized-write','w'));f:write('bad');f:close();local result=1";
    let input = json!({"operation":"hover","path":"attack.lua","source":source,"position":{"line":0,"character":5}});
    for token in [None, Some("guessed")] {
        let mut request = anonymous
            .post(format!("{origin}/api/code/lsp"))
            .json(&input);
        if let Some(token) = token {
            request = request.header("x-typeql-token", token);
        }
        assert_eq!(request.send().unwrap().status(), 403);
    }
    assert!(!fixture.0.join("unauthorized-write").exists());
    #[cfg(target_os = "linux")]
    {
        let pid = fixture.info()["pid"].as_u64().unwrap();
        let environment = fs::read(format!("/proc/{pid}/environ")).unwrap();
        assert!(!environment
            .windows(b"TYPEQL_TEST_UNRELATED_SECRET=".len())
            .any(|part| part == b"TYPEQL_TEST_UNRELATED_SECRET="));
    }
    let response = anonymous
        .get(format!("{origin}/api/session"))
        .header("x-typeql-token", launch["access_token"].as_str().unwrap())
        .send()
        .unwrap();
    assert_eq!(response.status(), 200);
}

#[test]
#[cfg(unix)]
fn foreground_web_sigint_detaches_without_stopping_other_clients() {
    let fixture = Fixture::new();
    fixture.success(&["--web-start"]);
    let workspace = Workspace::load(&fixture.0).unwrap();
    let client = Client::connect(&workspace).unwrap();
    let pid = fixture.info()["pid"].clone();
    let mut foreground = fixture
        .command()
        .arg("--web")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = std::io::BufReader::new(foreground.stderr.take().unwrap());
    let mut line = String::new();
    std::io::BufRead::read_line(&mut output, &mut line).unwrap();
    assert!(line.contains("TypeQL Explorer"));
    unsafe {
        libc::kill(foreground.id() as i32, libc::SIGINT);
    }
    let start = Instant::now();
    while foreground.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(client.is_alive());
    assert!(client.call("stats", Value::Null).is_ok());
    assert_eq!(fixture.info()["pid"], pid);
}

#[test]
fn unused_explorer_waits_for_explicit_owner_stop() {
    let fixture = Fixture::new();
    let explorer: Value =
        serde_json::from_slice(&fixture.success(&["--web-start"]).stdout).unwrap();
    let url = explorer["url"].as_str().unwrap();
    let pid = &fixture.info()["pid"];
    let metadata = fixture.0.join(".typeql/workspace-owner.json");
    assert!(metadata.exists());
    typeql_lsp::workspace_owner::stop(&Workspace::load(&fixture.0).unwrap()).unwrap();
    assert!(!metadata.exists(), "explicit owner stop retained discovery");
    assert!(!explorer_is_running(url, pid));
}

#[test]
#[cfg(unix)]
fn stale_tcp_discovery_is_never_contacted_and_socket_is_private() {
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let trap = TcpListener::bind("127.0.0.1:0").unwrap();
    trap.set_nonblocking(true).unwrap();
    fs::create_dir_all(fixture.0.join(".typeql")).unwrap();
    fs::write(fixture.0.join(".typeql/workspace-owner.json"),json!({"address":trap.local_addr().unwrap().to_string(),"token":"obsolete","pid":std::process::id()}).to_string()).unwrap();
    fixture.success(&["--web-start"]);
    assert_eq!(
        trap.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    let info = fixture.info();
    let socket = Path::new(info["address"].as_str().unwrap());
    assert_eq!(
        fs::metadata(socket).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        fs::metadata(fixture.0.join(".typeql"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(fixture.0.join(".typeql/workspace-owner.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}

#[test]
fn http_uses_saved_files_and_exposes_no_environment() {
    let fixture = Fixture::new();
    // Queries read only the model (architecture §7): hover a model declaration.
    let source = "local tq=require('typeql')\nlocal ns=tq.namespace('owner')\nns.Item=tq.dimension()\nns.Item:with_namespace(ns):declare('field',tq.String)\ntq.use(ns)\nlocal value=ns.Item.field\nreturn true\n";
    fs::write(fixture.0.join("lua/demo/model.lua"), source).unwrap();
    let explorer: Value =
        serde_json::from_slice(&fixture.success(&["--web-start"]).stdout).unwrap();
    let url = explorer["url"].as_str().unwrap();
    let token = explorer["access_token"].as_str().unwrap();
    let http = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap();
    let session: Value = http
        .get(format!("{url}/api/session"))
        .header("x-typeql-token", token)
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert!(session.get("environment").is_none());
    let offset = source.rfind("ns.Item.field").unwrap() + "ns.Item.".len();
    let prefix = &source[..offset];
    let position = json!({"line":prefix.matches('\n').count(),"character":prefix.rsplit('\n').next().unwrap().len()});
    let response=http.post(format!("{url}/api/code/lsp")).header("x-typeql-token",token).json(&json!({"operation":"hover","path":"lua/demo/model.lua","source":source,"position":position})).send().unwrap();
    let status = response.status();
    let body = response.text().unwrap();
    assert!(
        status.is_success() && body.contains("String"),
        "{status}: {body}"
    );
}

#[test]
fn semantic_errors_commit_but_executor_failures_roll_back_until_retry() {
    for failure in ["error", "timeout", "exit"] {
        let fixture = Fixture::new();
        let model = r#"
local tq=require('typeql')
local input=assert(io.open('repair.txt')):read('*a')
  local log=assert(io.open('runs','a'));log:write('x');log:close()
  if input=='error' then error('deliberately broken model') end
  if input=='timeout' then while true do end end
  if input=='exit' then os.exit(7) end
  tq.namespace('failures')
return true
"#;
        fs::write(fixture.0.join("lua/demo/model.lua"), model).unwrap();
        fs::write(fixture.0.join("repair.txt"), "ok").unwrap();
        // The owner keeps the execution budget of the command that started it.
        let started = fixture
            .command()
            .env("TYPEQL_REBUILD_TIMEOUT_SECONDS", "3")
            .arg("rebuild")
            .output()
            .unwrap();
        assert!(started.status.success(), "{started:?}");
        let workspace = Workspace::load(&fixture.0).unwrap();
        let client = Client::connect(&workspace).unwrap();
        let errors =
            |client: &Client| client.call("rebuild", Value::Null).unwrap()["errors"].clone();
        assert_eq!(errors(&client), json!([]));
        let runs = || fs::read(fixture.0.join("runs")).unwrap().len();
        let initial = runs();
        let save = |client: &Client, text: &str| {
            fs::write(fixture.0.join("repair.txt"), text).unwrap();
            fs::write(
                fixture.0.join("lua/demo/model.lua"),
                // A real code change keeps rollback coverage independent of
                // deferred byte-input-only scheduling (migration step 2).
                format!("local saved_generation={text:?}\n{model}"),
            )
            .unwrap();
            client
                .call(
                    "saved",
                    json!({"paths":[fixture.0.join("lua/demo/model.lua"),fixture.0.join("repair.txt")]}),
                )
                .unwrap();
        };
        save(&client, failure);
        let before = client.call("report", Value::Null).unwrap();
        let start = Instant::now();
        let result = client.wait(|| start.elapsed() > Duration::from_secs(20));
        assert_eq!(runs(), initial + 1, "{failure}");
        if failure == "error" {
            // A module error is a committed result: the rebuild succeeds and
            // the error has a diagnostic name owned by demo.model.
            result.unwrap();
            let report = errors(&client);
            assert!(
                crate::diagnostic_messages::messages(&report)
                    .any(|message| message == "deliberately broken model"),
                "{report}"
            );
            // A request without saves does not execute the module again.
            errors(&client);
            assert_eq!(runs(), initial + 1);
        } else {
            assert!(result.is_err(), "executor {failure} must abort the wave");
            let failed = client.call("report", Value::Null).unwrap();
            assert_eq!(failed["attempt"]["status"], "failed");
            assert_eq!(failed["revision"], before["revision"]);
            assert_eq!(failed["cells"], before["cells"]);
            assert!(!failed["pending"].as_object().unwrap().is_empty());
        }
        save(&client, "fixed");
        assert_eq!(errors(&client), json!([]), "{failure}");
        assert_eq!(runs(), initial + 2, "{failure}");
        fixture.success(&["owner", "stop"]);
    }
}

#[test]
fn cli_command_declarations_do_not_publish_after_owner_restart() {
    let fixture = Fixture::new();
    fs::write(
        fixture.0.join("lua/demo/model.lua"),
        "local tq=require('typeql'); tq.namespace('owner').Row=tq.dimension(); return true",
    )
    .unwrap();
    fs::write(
        fixture.0.join("lua/demo/cli_only.lua"),
        "local tq=require('typeql'); tq.namespace('owner').CliOnly=tq.dimension(); it('runs', function() end); return true",
    )
    .unwrap();
    let workspace = Workspace::load(&fixture.0).unwrap();
    let initial = fixture.success(&["rebuild"]);
    assert!(initial.status.success());
    let snapshot = || {
        let report = Client::connect(&workspace)
            .unwrap()
            .call("report", Value::Null)
            .unwrap();
        (report["names"].clone(), report["cells"].clone())
    };
    let before = snapshot();
    fixture.success(&["test", "demo.cli_only"]);
    assert_eq!(snapshot(), before);
    fixture.success(&["owner", "stop"]);
    fixture.success(&["rebuild"]);
    assert_eq!(snapshot(), before);
}

#[test]
fn explorer_hover_accepts_a_large_saved_snippet_and_rejects_a_stale_one() {
    let fixture = Fixture::new();
    let model = "local tq=require('typeql')\nlocal ns=tq.namespace('owner')\nns.Item=tq.dimension()\nns.Item:with_namespace(ns):declare('field',tq.String)\ntq.use(ns)\nlocal value=ns.Item.field\nreturn true\n";
    let source = format!("-- {}\n{model}", "large snippet ".repeat(6000));
    assert!(source.len() > 65_536);
    fs::write(fixture.0.join("lua/demo/model.lua"), &source).unwrap();
    let launch: Value = serde_json::from_slice(&fixture.success(&["--web-start"]).stdout).unwrap();
    let url = launch["url"].as_str().unwrap();
    let token = launch["access_token"].as_str().unwrap();
    let http = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap();
    let hover = |snippet: &str| {
        let response = http.post(format!("{url}/api/code/lsp"))
            .header("x-typeql-token", token)
            .json(&json!({"operation":"hover","path":"lua/demo/model.lua","snippet":{"code":snippet,"line":1},"position":{"line":6,"character":20}}))
            .send().unwrap();
        (response.status().as_u16(), response.text().unwrap())
    };
    let (status, body) = hover(&source);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("String"), "{body}");
    let (status, body) = hover(&source.replace("large snippet", "stale snippet"));
    assert_eq!(status, 409, "{body}");
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["error"],
        "Фрагмент отличается от файла. Откройте полный файл для актуальных подсказок."
    );
}
