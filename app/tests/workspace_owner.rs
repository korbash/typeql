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
        let mut command = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"));
        command
            .current_dir(&self.0)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_LSP_TRUST_PROJECT", "1")
            .env("TYPEQL_EXPLORER_AUTOSTART", "0")
            .env("TYPEQL_RECALCULATION_TIMEOUT_SECONDS", "1")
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
        child.wait_with_output().unwrap()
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
        let _ = fs::remove_dir_all(&self.0);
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
fn unused_explorer_does_not_keep_the_workspace_owner_alive() {
    let fixture = Fixture::new();
    let explorer: Value =
        serde_json::from_slice(&fixture.success(&["--web-start"]).stdout).unwrap();
    let metadata = fixture.0.join(".typeql/workspace-owner.json");
    let deadline = Instant::now() + Duration::from_secs(40);
    while metadata.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!metadata.exists(), "An idle Explorer retained its owner");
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
fn editor_http_bridge_exposes_no_environment_and_private_inputs_remain_isolated() {
    let fixture = Fixture::new();
    let source="local tq=require('typeql')\nlocal kind=os.getenv('TYPEQL_CLIENT_KIND') and tq.Number or tq.String\nlocal p=tq.project()\nlocal Model=p:dimension{name='Local',metrics={field=tq.returns(kind)}}\nlocal value=Model.field\nlocal result = value\n";
    fs::write(fixture.0.join("view.lua"), source).unwrap();
    let a = typeql_lsp::live::serve(&fixture.0, Default::default()).unwrap();
    let b = typeql_lsp::live::serve(&fixture.0, Default::default()).unwrap();
    a.set_environment(json!({"TYPEQL_CLIENT_KIND":"number","SECRET":"do-not-export"}));
    b.set_environment(json!({}));
    let buffers: Value = reqwest::blocking::get(&a.endpoint).unwrap().json().unwrap();
    assert!(buffers.get("environment").is_none());
    assert!(!buffers.to_string().contains("SECRET"));
    let explorer: Value =
        serde_json::from_slice(&fixture.success(&["--web-start"]).stdout).unwrap();
    let url = explorer["url"].as_str().unwrap();
    let http = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap();
    let session: Value = http
        .get(format!("{url}/api/session"))
        .send()
        .unwrap()
        .json()
        .unwrap();
    for (provider, expected) in [
        (&a.endpoint, "abs()"),
        (&b.endpoint, "substring()"),
        (&a.endpoint, "abs()"),
    ] {
        let response=http.post(format!("{url}/api/code/lsp")).header("x-typeql-token",session["token"].as_str().unwrap())
            .json(&json!({"operation":"hover","path":"view.lua","position":{"line":5,"character":18},"locator":{"provider":provider}})).send().unwrap();
        let status = response.status();
        let body = response.text().unwrap();
        assert!(
            status.is_success() && body.contains(expected),
            "{status}: {body}"
        );
    }
    // Changing a previously observed value invalidates the ready-result cache.
    a.set_environment(json!({}));
    let response=http.post(format!("{url}/api/code/lsp")).header("x-typeql-token",session["token"].as_str().unwrap())
        .json(&json!({"operation":"hover","path":"view.lua","position":{"line":5,"character":18},"locator":{"provider":a.endpoint}})).send().unwrap();
    assert!(response.text().unwrap().contains("substring()"));
}

#[test]
fn failed_and_timed_out_recipes_do_not_block_independent_work_or_retry_unchanged_inputs() {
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
        {
            let start = Instant::now();
            client
                .wait(|| start.elapsed() > Duration::from_secs(20))
                .unwrap();
        }
        let errors = fixture.success(&["--run", "errors.lua"]);
        let report: String = String::from_utf8(errors.stdout).unwrap();
        assert!(report.contains("message"), "{failure}: {report}");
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
        client.call("saved", Value::Null).unwrap();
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
