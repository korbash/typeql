//! Production owner transport, lifecycle and recalculation, across real processes.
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
        fs::write(root.join("lua/demo/model.lua"),"local tq=require('typeql');return function() return {project=tq.project{name='owner'}} end").unwrap();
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
            .env("TYPEQL_RECALCULATION_TIMEOUT_SECONDS", "1")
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

#[test]
fn explorer_is_owned_and_stop_closes_http_and_all_client_sessions() {
    let fixture = Fixture::new();
    let first: Value = serde_json::from_slice(&fixture.success(&["--web-start"]).stdout).unwrap();
    let second: Value = serde_json::from_slice(&fixture.success(&["--web-start"]).stdout).unwrap();
    assert_eq!(first, second);
    let url = first["url"].as_str().unwrap();
    let health: Value = reqwest::blocking::get(format!("{url}/api/health"))
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(health["pid"], fixture.info()["pid"]);
    let client = Client::connect(&Workspace::load(&fixture.0).unwrap()).unwrap();
    fixture.success(&["owner", "stop"]);
    assert!(!client.is_alive());
    assert!(reqwest::blocking::get(format!("{url}/api/health")).is_err());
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
    for path in ["/api/session", "/api/catalog", "/api/code/files"] {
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
fn a_larger_budget_can_finish_a_recipe_without_changing_its_inputs() {
    let fixture = Fixture::new();
    let model = r#"local tq=require('typeql');return function()
      local p=tq.project();return {project=p,queries={slow=function()
        local f=assert(io.open('attempts','a'));f:write('x');f:close()
        local input=assert(io.open('mode')):read('*a')
        if input=='slow' then local finish=os.clock()+2;while os.clock()<finish do end end
        return tq.String
      end}}
    end"#;
    fs::write(fixture.0.join("lua/demo/model.lua"), model).unwrap();
    fs::write(fixture.0.join("mode"), "fast").unwrap();
    fs::write(fixture.0.join("verify.lua"),"local N=require('typeql.native');assert(#N.request{operation='storage',method='work_errors'}==0);local work=N.request{operation='storage',method='stale_work'};assert(#work.applications==0)").unwrap();
    fs::write(fixture.0.join("seed.lua"),"local D=require('typeql.runtime.definitions');local p=D.load('demo.model');D.call(p.queries.slow)").unwrap();
    fixture.success(&["--run", "seed.lua"]);
    fs::write(fixture.0.join("mode"), "slow").unwrap();
    fs::write(
        fixture.0.join("lua/demo/model.lua"),
        format!("{model}\n-- replay with slow input\n"),
    )
    .unwrap();
    let workspace = Workspace::load(&fixture.0).unwrap();
    let client = Client::connect(&workspace).unwrap();
    client
        .call("saved", json!({"paths":[fixture.0.join("repair.txt")]}))
        .unwrap();
    let before = client.call("report", Value::Null).unwrap();
    let start = Instant::now();
    assert!(
        client
            .wait(|| start.elapsed() > Duration::from_secs(20))
            .is_err(),
        "builder execution limit must roll back"
    );
    let failed = client.call("report", Value::Null).unwrap();
    assert_eq!(failed["attempt"]["status"], "failed");
    assert_eq!(failed["revision"], before["revision"]);
    assert_eq!(failed["cells"], before["cells"]);
    assert!(!failed["pending"].as_object().unwrap().is_empty());
    assert_eq!(fs::read(fixture.0.join("attempts")).unwrap().len(), 2);
    fixture.success(&["owner", "stop"]);
    drop(client);
    // Only the execution budget changes; persisted source and data stay identical.
    let mut larger = fixture
        .command()
        .env("TYPEQL_RECALCULATION_TIMEOUT_SECONDS", "5")
        .arg("--web-start")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    assert!(larger.wait().unwrap().success());
    let client = Client::connect(&workspace).unwrap();
    let start = Instant::now();
    client
        .wait(|| start.elapsed() > Duration::from_secs(20))
        .unwrap();
    assert_eq!(fs::read(fixture.0.join("attempts")).unwrap().len(), 3);

    fixture.success(&["--run", "verify.lua"]);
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
    let metadata = fixture.0.join(".typeql/workspace-owner.json");
    assert!(metadata.exists());
    typeql_lsp::workspace_owner::stop(&Workspace::load(&fixture.0).unwrap()).unwrap();
    assert!(!metadata.exists(), "explicit owner stop retained discovery");
    assert!(
        reqwest::blocking::get(format!("{}/api/health", explorer["url"].as_str().unwrap()))
            .is_err()
    );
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
    let source = "local tq=require('typeql')\nreturn function()\nlocal p=tq.project{name='owner'}\nlocal Model=p:dimension{name='Item',identity=tq.Number,metrics={field=tq.returns(tq.String)}}\nreturn {project=p,Model=Model}\nend\n";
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
    let response=http.post(format!("{url}/api/code/lsp")).header("x-typeql-token",token).json(&json!({"operation":"hover","path":"lua/demo/model.lua","source":source,"position":{"line":3,"character":8}})).send().unwrap();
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
return function()
  local p=tq.project{name='failures'}
  local bad=function()
    local input=assert(io.open('repair.txt')):read('*a')
    local log=assert(io.open('bad-runs','a'));log:write('x');log:close()
    if input=='error' then error('deliberately broken recipe') end
    if input=='timeout' then while true do end end
    if input=='exit' then os.exit(7) end
    return tq.String
  end
  local good=function()
    local log=assert(io.open('good-runs','a'));log:write('x');log:close()
    return tq.String
  end
  return {project=p,queries={bad=bad,good=good}}
end
"#;
        fs::write(fixture.0.join("lua/demo/model.lua"), model).unwrap();
        fs::write(fixture.0.join("repair.txt"), "ok").unwrap();
        fs::write(fixture.0.join("seed.lua"),r#"local D=require('typeql.runtime.definitions');local p=D.load('demo.model');D.call(p.queries.bad);D.call(p.queries.good)"#).unwrap();
        fs::write(fixture.0.join("errors.lua"),r#"local N=require('typeql.native');print(require('typeql.json').encode(N.request{operation='storage',method='work_errors'}))"#).unwrap();
        fixture.success(&["--run", "seed.lua"]);
        let initial = fs::read(fixture.0.join("good-runs")).unwrap().len();
        fs::write(fixture.0.join("repair.txt"), failure).unwrap();
        fs::write(
            fixture.0.join("lua/demo/model.lua"),
            model.replace("tq.String", "tq.Number"),
        )
        .unwrap();
        // A native read through the same owner waits for its persistent wave.
        let workspace = Workspace::load(&fixture.0).unwrap();
        let client = Client::connect(&workspace).unwrap();
        client
            .call(
                "saved",
                json!({"paths":[fixture.0.join("lua/demo/model.lua")]}),
            )
            .unwrap();
        client
            .call("saved", json!({"paths":[fixture.0.join("repair.txt")]}))
            .unwrap();
        let before = client.call("report", Value::Null).unwrap();
        let start = Instant::now();
        let result = client.wait(|| start.elapsed() > Duration::from_secs(20));
        if failure != "error" {
            assert!(result.is_err(), "executor {failure} must abort the wave");
            let failed = client.call("report", Value::Null).unwrap();
            assert_eq!(failed["attempt"]["status"], "failed");
            assert_eq!(failed["revision"], before["revision"]);
            assert_eq!(failed["cells"], before["cells"]);
            assert!(!failed["pending"].as_object().unwrap().is_empty());
            let attempts = fs::read(fixture.0.join("bad-runs")).unwrap().len();
            fs::write(fixture.0.join("repair.txt"), "fixed").unwrap();
            client
                .call("saved", json!({"paths":[fixture.0.join("repair.txt")]}))
                .unwrap();
            let start = Instant::now();
            client
                .wait(|| start.elapsed() > Duration::from_secs(20))
                .unwrap();
            assert_eq!(
                fs::read(fixture.0.join("bad-runs")).unwrap().len(),
                attempts + 1
            );
            assert!(fs::read(fixture.0.join("good-runs")).unwrap().len() > initial);
            let repaired = fixture.success(&["--run", "errors.lua"]);
            assert_eq!(String::from_utf8(repaired.stdout).unwrap().trim(), "[]");
            continue;
        }
        result.unwrap();
        let errors = fixture.success(&["--run", "errors.lua"]);
        let report: String = String::from_utf8(errors.stdout).unwrap();
        if failure == "timeout" {
            assert_eq!(report.trim(), "[]");
        } else {
            assert!(report.contains("message"), "{failure}: {report}");
        }
        assert!(
            fs::read(fixture.0.join("good-runs")).unwrap().len() > initial,
            "independent recipe was skipped: {failure}"
        );
        let failed = fs::read(fixture.0.join("bad-runs")).unwrap().len();
        for _ in 0..3 {
            fixture.success(&["--run", "errors.lua"]);
        }
        assert_eq!(
            fs::read(fixture.0.join("bad-runs")).unwrap().len(),
            failed,
            "failed recipe retried: {failure}"
        );
        fs::write(fixture.0.join("repair.txt"), "fixed").unwrap();
        // Saving a model input also wakes the owner for a failed, aborted read.
        client
            .call("saved", json!({"paths":[fixture.0.join("repair.txt")]}))
            .unwrap();
        {
            let start = Instant::now();
            client
                .wait(|| start.elapsed() > Duration::from_secs(20))
                .unwrap();
        }
        let repaired = fixture.success(&["--run", "errors.lua"]);
        assert_eq!(
            String::from_utf8(repaired.stdout).unwrap().trim(),
            "[]",
            "{failure}"
        );
        assert_eq!(
            fs::read(fixture.0.join("bad-runs")).unwrap().len(),
            failed + 1,
            "repair not replayed: {failure}"
        );
    }
}
