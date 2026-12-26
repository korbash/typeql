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
        fs::write(root.join("typeql.json"), json!({"library":sdk}).to_string()).unwrap();
        fs::write(
            root.join("lua/demo/model.lua"),
            "tq.namespace('owner');return true",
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
            .env_remove("TYPEQL_STORE_INPUTS");
        command
    }
    fn capture(&self, args: &[&str]) -> std::io::Result<Output> {
        let [output] = crate::cli_output::run([self.command()], args, Duration::from_secs(25))?;
        Ok(output)
    }
    fn run(&self, args: &[&str]) -> Output {
        let mut result = self
            .capture(args)
            .unwrap_or_else(|e| panic!("Owner command {args:?}: {e}"));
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
        if let Err(error) = self.capture(&["owner", "stop"]) {
            if !std::thread::panicking() {
                panic!(
                    "Owner stop failed ({error}), logs retained at {}",
                    self.0.display()
                );
            }
            eprintln!("Owner stop failed during cleanup: {error}");
        }
        if std::thread::panicking() {
            eprintln!("owner failure logs retained at {}", self.0.display());
        } else {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

#[test]
fn check_streams_a_publication_larger_than_one_frame() {
    let fixture = Fixture::new();
    // Expand the inventory without the cost of building thousands of formulas.
    fs::write(
        fixture.0.join("lua/demo/model.lua"),
        r#"
local n = tq.namespace("wide")
local prefix = string.rep("a", 70000)
for i = 1, 128 do n[prefix .. i] = tq.Number end
"#,
    )
    .unwrap();
    let output = fixture.success(&["check"]);
    assert!(output.stdout.len() > typeql_protocol::protocol::MAX_MESSAGE_BYTES);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["errors"], json!([]));
    let names = report["names"].as_array().unwrap();
    assert_eq!(names.iter().filter(|n| n[0] == "wide").count(), 128);
}

#[test]
fn owner_streams_both_data_catalogs_and_keeps_address_filtering_exact() {
    let fixture = Fixture::new();
    fs::write(
        fixture.0.join("scope.json"),
        r#"{"connection":"local","role":"reader","policy":"all"}"#,
    )
    .unwrap();
    fs::write(
        fixture.0.join("lua/demo/model.lua"),
        r#"
local n = tq.namespace("wide")
local data = tq.namespace("inputs")
tq.use(n)
tq.set_default_namespace(n)
local prefix = string.rep("a", 56000)
for i = 1, 24 do
    local name = "Probe_" .. i .. "_"
    local D = tq.dimension{key=tq.Integer}
    n[name] = D

    D:declare("value", tq.String)
    local t = D:materialized_as{database="main", table=name .. prefix}
    t.ID = D.id.key[1]
    t.VAL = D.value
    data[name .. prefix] = t
end
"#,
    )
    .unwrap();
    let get = |args: &[&str]| {
        let out = fixture.success(args);
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let large = |catalog: &Value| {
        let size = serde_json::to_vec(catalog).unwrap().len();
        assert!(
            size > typeql_protocol::protocol::MAX_MESSAGE_BYTES,
            "{size}"
        );
    };
    let all = get(&["data-tests"]);
    large(&all);
    let filter = "Probe_12_";
    let expected: Vec<_> = all
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["id"].as_str().unwrap().contains(filter))
        .collect();
    assert!(!expected.is_empty());
    assert_eq!(all.as_array().unwrap().len(), 24 * expected.len());
    assert_eq!(get(&["data-tests", filter]), json!(expected));
    drop(all);
    let batch = get(&["data-tests", "--batch", "--scope", "scope.json"]);
    large(&batch);
    let checks = batch["checks"].as_array().unwrap();
    let ids = checks
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(ids.len(), checks.len());
    assert!(checks.len() >= 24);
    assert!(batch["jobs"].as_array().unwrap().len() >= 24);
}

#[test]
fn offline_release_checks_every_read_contract_before_a_runner_is_needed() {
    let fixture = Fixture::new();
    fs::write(
        fixture.0.join("scope.json"),
        r#"{"connection":"local","role":"reader","policy":"all"}"#,
    )
    .unwrap();
    let source = r#"
local n = tq.namespace("devices")
local db = tq.namespace("inventory")
tq.use(n)
tq.set_default_namespace(n)
n.Sensor = tq.dimension{key=tq.Integer}

n.Sensor:declare("low", tq.Integer | nil)
n.Sensor:declare("high", tq.Integer | nil)
for _,kind in ipairs{"input", "cache"} do
    local t = n.Sensor:materialized_as{database="LAB.TEST", table=kind,
        refresh=kind == "cache" and {mode="full"} or nil}
    t.ID=n.Sensor.id.key[1]
    t.LOW=n.Sensor.low
    t.HIGH=n.Sensor.high
    db[kind]=t
end
"#;
    let aliases = r#"
for _,name in ipairs{"First", "Second"} do
    local D=tq.dimension{key=tq.Integer}
    n[name]=D

    D:declare("low", tq.Integer)
    D:declare("high", tq.Integer)
    local t=D:materialized_as{database="LAB.TEST", table="cache"}
    t.ID=D.id.key[1]
    t.LOW=D.low
    t.HIGH=D.high
    db[name]=t
end
"#;
    let args = [
        "refresh",
        "--preflight",
        "--dialect",
        "snowflake",
        "--scope",
        "scope.json",
    ];
    let path = fixture.0.join("lua/demo/model.lua");
    fs::write(&path, source).unwrap();
    let preview: Value = serde_json::from_slice(&fixture.success(&args).stdout).unwrap();
    assert!(preview["request"]["targets"]["inventory.cache"].is_object());
    fs::write(&path, format!("{source}{aliases}")).unwrap();
    fixture.success(&args);
    // A different physical carrier still needs an explicit conversion.
    let wrong = aliases.replace("tq.Integer)", "tq.String)");
    fs::write(&path, format!("{source}{wrong}")).unwrap();
    let error = fixture.run(&args);
    assert!(!error.status.success());
    let errors = String::from_utf8_lossy(&error.stderr);
    for alias in ["First", "Second"] {
        for field in ["LOW", "HIGH"] {
            assert!(
                errors
                    .lines()
                    .any(|line| line.contains(&format!("inventory.{alias}"))
                        && line.contains(field)
                        && line.contains("inventory.cache")
                        && line.contains("expected String")
                        && line.to_lowercase().contains("null")),
                "{errors}"
            );
        }
    }
    fs::write(
        &path,
        format!(
            "{source}{}",
            aliases.replace("tq.Integer)", "tq.Integer | nil)")
        ),
    )
    .unwrap();
    fixture.success(&args);
}

#[test]
fn nullable_writer_allows_a_strict_metric_on_the_filtered_domain() {
    let fixture = Fixture::new();
    fs::write(
        fixture.0.join("scope.json"),
        r#"{"connection":"lab","role":"writer","policy":"all"}"#,
    )
    .unwrap();
    let source = r#"
local n = tq.namespace("instruments")
local db = tq.namespace("inventory")
tq.use(n)
tq.set_default_namespace(n)
n.Sensor = tq.dimension{key=tq.Integer}
local Sensor = n.Sensor
Sensor.identifier=Sensor.id.key[1]
Sensor:declare("level", tq.Integer | nil)
for _,name in ipairs{"incoming", "cache"} do
    local t = Sensor:materialized_as{
        database="main", table=name,
        refresh=name == "cache" and {mode="full"} or nil,
    }
    t.ID = Sensor.id.key[1]
    t.LEVEL = Sensor.level
    db[name] = t
end
local Row = tq.dimension{key=tq.Integer}
n.Row = Row
Row.identifier=Row.id.key[1]
Row:declare("raw_level", tq.Integer | nil)
local t = Row:materialized_as{database="main", table="cache"}
t.ID = Row.id.key[1]
t.LEVEL = Row.raw_level
db.readings = t
n.Measured = Row:filter(Row.raw_level:is_not())
n.Measured.level = n.Measured.raw_level:as_type(tq.Integer)
"#;
    let path = fixture.0.join("lua/demo/model.lua");
    let args = [
        "refresh",
        "--preflight",
        "--dialect",
        "snowflake",
        "--scope",
        "scope.json",
    ];
    // A row selector does not exempt rejected rows from the physical contract.
    let strict = source
        .split("db.readings")
        .next()
        .unwrap()
        .replace("raw_level\", tq.Integer | nil", "raw_level\", tq.Integer");
    fs::write(
        &path,
        format!(
            r#"{strict}
t:with_inverse(function(rows) return rows:filter(rows.LEVEL:is_not()) end)
db.readings = t
"#
        ),
    )
    .unwrap();
    fixture.success(&args);

    fs::write(&path, source).unwrap();
    fs::write(
        fixture.0.join("report.lua"),
        r#"
local n = tq.use("instruments", {only={"identifier","level"}})
return n.Measured
"#,
    )
    .unwrap();
    fixture.success(&args);
    let inspect = |name| -> Value {
        serde_json::from_slice(&fixture.success(&["inspect", name, "--json"]).stdout).unwrap()
    };
    let measured = inspect("instruments.Measured");
    assert!(measured["columns"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == "level" && c["type"]["name"] == "Integer"));
    let query: Value =
        serde_json::from_slice(&fixture.success(&["sql", "report.lua", "--json"]).stdout).unwrap();
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE cache(ID INTEGER, LEVEL INTEGER);
        INSERT INTO cache VALUES (1,NULL),(2,0),(3,-5);",
    )
    .unwrap();
    let mut statement = db.prepare(query["sql"].as_str().unwrap()).unwrap();
    let mut rows = statement
        .query_map([], |r| {
            Ok((r.get::<_, i64>("identifier")?, r.get::<_, i64>("level")?))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    rows.sort();
    assert_eq!(rows, [(2, 0), (3, -5)]);
}

fn explorer_is_running(url: &str, pid: &Value) -> bool {
    // A different workspace can bind the same port as soon as this owner exits.
    reqwest::blocking::get(format!("{url}/api/health"))
        .and_then(|health| health.json::<Value>())
        .is_ok_and(|health| &health["pid"] == pid)
}

#[test]
fn explorer_is_a_separate_client_and_stop_closes_http_and_all_client_sessions() {
    let fixture = Fixture::new();
    let first: Value = serde_json::from_slice(&fixture.success(&["--web-start"]).stdout).unwrap();
    let second: Value = serde_json::from_slice(&fixture.success(&["--web-start"]).stdout).unwrap();
    assert_eq!(first, second);
    let url = first["url"].as_str().unwrap();
    let health = reqwest::blocking::get(format!("{url}/api/health")).unwrap().json::<Value>().unwrap();
    let pid = &health["pid"];
    assert_ne!(pid, &fixture.info()["pid"]);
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
fn explorer_pins_the_snowflake_owner_path_across_web_launchers() {
    let fixture = Fixture::new();
    let first = fixture.0.join("owner-a.json");
    let other = fixture.0.join("owner-b.json");
    for path in [&first, &other] {
        fs::write(path, "[]").unwrap();
    }
    let launch = |action: &str, path: Option<&std::path::Path>| {
        let mut command = fixture.command();
        for name in typeql_lsp::web::settings::ENVIRONMENT_VARIABLES {
            command.env_remove(name);
        }
        if let Some(path) = path {
            command.env("TYPEQL_SNOWFLAKE_OWNER", path);
        }
        let [result] =
            crate::cli_output::run([command], &[action], Duration::from_secs(30)).unwrap();
        result
    };
    let initial = launch("--web-start", Some(&first));
    assert!(
        initial.status.success(),
        "{}",
        String::from_utf8_lossy(&initial.stderr)
    );
    let owner = fixture.info()["pid"].clone();
    assert_eq!(launch("--web-start", Some(&first)).stdout, initial.stdout);
    for (action, path) in [("--web-start", None), ("--web", Some(other.as_path()))] {
        let mismatch = launch(action, path);
        assert!(!mismatch.status.success());
        assert!(String::from_utf8_lossy(&mismatch.stderr).contains("--web-stop"));
    }
    let relative = launch("--web-start", Some(std::path::Path::new("owner-a.json")));
    assert!(!relative.status.success());
    assert!(String::from_utf8_lossy(&relative.stderr).contains("absolute path"));
    assert!(launch("--web-stop", None).status.success());
    let restarted = launch("--web-start", Some(&other));
    assert!(restarted.status.success());
    assert_ne!(restarted.stdout, initial.stdout);
    assert_eq!(fixture.info()["pid"], owner);
}

#[test]
fn explorer_uses_the_requesting_client_environment_or_is_incompatible() {
    let fixture = Fixture::new();
    let run = |args: &[&str], environment: &[(&str, &str)]| {
        let mut command = fixture.command();
        for name in typeql_lsp::web::settings::ENVIRONMENT_VARIABLES {
            command.env_remove(name);
        }
        command
            .args(args)
            .envs(environment.iter().copied())
            .output()
            .unwrap()
    };
    let stderr = |output: Output| {
        assert!(!output.status.success());
        String::from_utf8(output.stderr).unwrap()
    };
    // The owner is launched without Explorer settings; the first Explorer
    // client supplies its own.
    assert!(run(&["rebuild"], &[]).status.success());
    let limited = [("SNOWFLAKE_MAX_ROWS", "55")];
    let first = run(&["--web-start"], &limited);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let second = run(&["--web-start"], &limited);
    assert_eq!(first.stdout, second.stdout);
    let incompatible = "typeql-lsp: В workspace запущен несовместимый Explorer. Выполните typeql --web-stop перед обновлением конфигурации.\n";
    assert_eq!(stderr(run(&["--web-start"], &[])), incompatible);
    assert_eq!(
        stderr(run(
            &["--web-start"],
            &[
                ("SNOWFLAKE_MAX_ROWS", "55"),
                ("SNOWFLAKE_DATABASE", "OTHER")
            ]
        )),
        incompatible
    );
    assert_eq!(
        stderr(run(&["--web"], &[("SNOWFLAKE_MAX_ROWS", "0")])),
        "typeql-lsp: Некорректная настройка SNOWFLAKE_MAX_ROWS (environment): ожидается целое число от 1 до 100000\n"
    );
    let owner = fixture.info()["pid"].clone();
    fixture.success(&["--web-stop"]);
    assert!(run(&["--web-start"], &[]).status.success());
    assert_eq!(fixture.info()["pid"], owner);
    // doctor reports the values this client's Explorer uses.
    let doctor: Value = serde_json::from_slice(&run(&["doctor"], &limited).stdout).unwrap();
    assert_eq!(
        doctor["execution"]["max_rows"],
        json!({"value": 55, "source": "environment"})
    );
    fixture.success(&["owner", "stop"]);
    assert_eq!(
        stderr(run(&["--web"], &[("SNOWFLAKE_MAX_ROWS", "0")])),
        "typeql-lsp: Некорректная настройка SNOWFLAKE_MAX_ROWS (environment): ожидается целое число от 1 до 100000\n"
    );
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
            401
        );
    }
    let source = "local result=1";
    let input = json!({"operation":"hover","path":"attack.lua","source":source,"position":{"line":0,"character":5}});
    for (token, status) in [(None, 401), (Some("guessed"), 403)] {
        let mut request = anonymous
            .post(format!("{origin}/api/code/lsp"))
            .json(&input);
        if let Some(token) = token {
            request = request.header("x-typeql-token", token);
        }
        assert_eq!(request.send().unwrap().status(), status);
    }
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
    let health = reqwest::blocking::get(format!("{url}/api/health")).unwrap().json::<Value>().unwrap();
    let pid = &health["pid"];
    let metadata = fixture.0.join(".typeql/workspace-owner.json");
    assert!(metadata.exists());
    typeql_lsp::workspace_owner::stop(&Workspace::load(&fixture.0).unwrap()).unwrap();
    typeql_lsp::web::wait_for_stop(&fixture.0).unwrap();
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
    let source = "\nlocal ns=tq.namespace('owner')\nns.Item=tq.dimension{key=tq.Integer}\nns.Item:with_namespace(ns):declare('field',tq.String)\ntq.use(ns)\nlocal value=ns.Item.field\nreturn true\n";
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
    let response=http.post(format!("{url}/api/code/lsp")).header("x-typeql-token",token).json(&json!({"operation":"hover","path":"lua/demo/model.lua","sourceHash":typeql_lsp::web::settings::hash(source.as_bytes()),"position":position})).send().unwrap();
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
        // Model code reads no files (semantics §3.3): the failure is a constant
        // in the saved source. Each megabyte copy is one Lua instruction, so the
        // busy loop meets the rebuild deadline long before the execution budget.
        let model = r#"

  if input=='error' then error('deliberately broken model') end
  if input=='timeout' or input=='exit' then while true do local s=string.rep('x',1048576) end end
  tq.namespace('failures')
return true
"#;
        let source = |input: &str| format!("local input={input:?}\n{model}");
        fs::write(fixture.0.join("lua/demo/model.lua"), source("ok")).unwrap();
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
        // Started module executions, including ones that never reported back.
        let runs = || {
            crate::executions::worker_units(&fixture.0, "module")
                .iter()
                .filter(|unit| unit.is_none())
                .count()
        };
        let initial = runs();
        let save = |client: &Client, text: &str| {
            fs::write(fixture.0.join("lua/demo/model.lua"), source(text)).unwrap();
            client
                .call(
                    "saved",
                    json!({"paths":[fixture.0.join("lua/demo/model.lua")]}),
                )
                .unwrap();
        };
        save(&client, failure);
        let before = client.call("report", Value::Null).unwrap();
        // Model code cannot exit its process (no os): the executor dies from outside.
        #[cfg(target_os = "linux")]
        let killer = (failure == "exit").then(|| {
            let root = fixture.0.clone();
            std::thread::spawn(move || {
                crate::executions::wait_worker_running(&root, "module", Duration::from_secs(20));
                let workers = crate::executions::worker_processes(&root);
                assert_eq!(workers.len(), 1, "{workers:?}");
                assert_eq!(unsafe { libc::kill(workers[0], libc::SIGKILL) }, 0);
            })
        });
        let start = Instant::now();
        let result = client.wait(|| start.elapsed() > Duration::from_secs(20));
        #[cfg(target_os = "linux")]
        if let Some(killer) = killer {
            killer.join().unwrap();
        }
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
        " tq.namespace('owner').Row=tq.dimension{key=tq.Integer}; return true",
    )
    .unwrap();
    fs::write(
        fixture.0.join("lua/demo/cli_only.lua"),
        " tq.namespace('owner').CliOnly=tq.dimension{key=tq.Integer}; it('runs', function() end); return true",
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
    let model = "\nlocal ns=tq.namespace('owner')\nns.Item=tq.dimension{key=tq.Integer}\nns.Item:with_namespace(ns):declare('field',tq.String)\ntq.use(ns)\nlocal value=ns.Item.field\nreturn true\n";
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

#[test]
fn sql_max_lag_applies_to_one_compile_on_an_active_owner() {
    let fixture = Fixture::new();
    let path = fixture.0.join("report.lua");
    fs::write(
        &path,
        r#"
local ns = tq.namespace("shop")
tq.use(ns)
ns.Item = tq.dimension{key=tq.Integer}
local Item = ns.Item:with_namespace(ns)
Item.identifier = Item.id.key[1]
local t = ns.Item:materialized_as {
    database = "main", table = "items", max_lag = tq.minutes(15),
}
t.ID = t.id.key[1]
tq.namespace("dwh").ITEMS = t
Item:require_storage()
return Item
"#,
    )
    .unwrap();
    fixture.success(&["rebuild"]);
    let pid = fixture.info()["pid"].clone();
    let schema: Value = serde_json::from_slice(&fixture.success(&["schema"]).stdout).unwrap();
    let items = schema
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["table"] == "items")
        .unwrap();
    assert_eq!(items["max_lag"], 900);
    assert_eq!(items["recoveries"].as_array().unwrap().len(), 1);
    let result = fixture.success(&["sql", "report.lua", "--max-lag", "15m", "--json"]);
    let query: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(query["sql"].as_str().unwrap().contains("\"items\""));

    let stale = fixture.run(&["sql", "report.lua", "--max-lag", "14m"]);
    assert!(!stale.status.success(), "{stale:?}");
    let error = String::from_utf8_lossy(&stale.stderr);
    assert!(
        error.contains("max_lag") && error.contains("840"),
        "{error}"
    );
    let packet =
        json!({"selector": {"path": typeql_lsp::platform::normalized(&path)}, "max_lag": 840});
    let preview = fixture.run(&["preview", "--compile", &packet.to_string()]);
    assert!(!preview.status.success(), "{preview:?}");
    assert_eq!(preview.stderr, stale.stderr);
    fixture.success(&["sql", "report.lua"]);
    fixture.success(&["sql", "report.lua", "--explain", "--max-lag", "2h"]);
    assert_eq!(fixture.info()["pid"], pid);
}

#[test]
fn archived_measurements_survive_a_comment_edit_on_the_same_slice() {
    let fixture = Fixture::new();
    let path = fixture.0.join("report.lua");
    let source = r#"
local ns = tq.namespace("shop")
tq.use(ns)
ns.Item = tq.dimension{key=tq.Integer}
local Item = ns.Item:with_namespace(ns)
Item.identifier = Item.id.key[1]
local t = ns.Item:materialized_as {database = "main", table = "items"}
t.ID = t.id.key[1]
tq.namespace("dwh").ITEMS = t
return Item
"#;
    fs::write(&path, source).unwrap();
    let scope = json!({"connection":"demo","role":"reader","policy":"all"});
    fs::write(fixture.0.join("scope.json"), scope.to_string()).unwrap();
    let read = |args: &[&str]| -> Value {
        let output = fixture.command().args(args).output().unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let manifest = read(&[
        "data-tests",
        "--batch",
        "--scope",
        "scope.json",
        "--slice",
        "v1",
    ]);
    // Supply exactly one summary row per job. No database or adapter is needed.
    let results = manifest["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|job| {
            let counters = job["columns"].as_array().unwrap();
            let columns = counters.iter().map(|c| &c["column"]).collect::<Vec<_>>();
            let row = counters
                .iter()
                .map(|c| {
                    if c["source"]["kind"] == "observation" {
                        37
                    } else {
                        0
                    }
                })
                .collect::<Vec<_>>();
            json!({
                "job":job["id"], "fingerprint":job["fingerprint"], "slice":"v1",
                "outcome":{"kind":"summary","columns":columns,"rows":[row]}
            })
        })
        .collect::<Vec<_>>();
    let run = json!({
        "version":manifest["version"], "compiler":manifest["compiler"], "dialect":manifest["dialect"],
        "model":manifest["model"], "scope":scope, "slice":"v1", "observed_at":1, "results":results
    });
    fs::write(fixture.0.join("raw.json"), run.to_string()).unwrap();
    fs::write(
        fixture.0.join("archive.json"),
        json!({"manifest":manifest,"run":run}).to_string(),
    )
    .unwrap();
    let measured = |file: &str, slice: &str| {
        let query = read(&[
            "sql",
            "report.lua",
            "--json",
            "--explain-cost",
            "--statistics",
            file,
            "--scope",
            "scope.json",
            "--slice",
            slice,
        ]);
        assert_eq!(query["input_snapshot"]["common_snapshot"], false);
        assert!(query["input_snapshot"]["version"].is_null());
        query["search"]["cost"]["operations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|op| {
                op["kind"] == "read"
                    && op["left"] == 37
                    && op["basis"]
                        .as_str()
                        .is_some_and(|basis| basis.contains("physical_measurement"))
            })
    };
    assert!(measured("raw.json", "v1"));
    assert!(measured("archive.json", "v1"));
    let report = |file: &str| {
        read(&[
            "data-tests",
            "--report",
            file,
            "--scope",
            "scope.json",
            "--slice",
            "v1",
        ])
    };
    let accepted = report("archive.json");
    assert_eq!(accepted, report("raw.json"));
    assert!(accepted["rejection"].is_null());
    assert!(accepted["run_id"].is_string());
    fs::write(&path, format!("-- shifted declaration locations\n{source}")).unwrap();
    fixture.success(&["rebuild"]);
    // Neither a raw answer nor an archived check verdict proves the current
    // model. The archive can still supply compatible sizes for planning.
    let stale = report("archive.json");
    assert_eq!(stale["rejection"]["kind"], "model");
    assert_eq!(stale["run_id"], accepted["run_id"]);
    assert_eq!(stale, report("raw.json"));
    assert!(!measured("raw.json", "v1"));
    assert!(measured("archive.json", "v1"));
    assert!(!measured("archive.json", "v2"));
}

mod paid_coverage;
mod reference_keys;
mod receiver;
