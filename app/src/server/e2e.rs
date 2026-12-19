//! Like refresh_e2e, run after cargo build --examples for this profile.
#[path = "../../examples/support/refresh.rs"]
mod example;
#[path = "../../examples/support/history.rs"]
mod history_fixture;
#[path = "../../tests/support/temp_project.rs"]
mod temp_project;

use rusqlite::Connection;
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};
use temp_project::TempProject;
use typeql_lsp::server::*;
use typeql_protocol::refresh::{RefreshPlan, RefreshReceipt};

const SERVER: &str = env!("CARGO_BIN_EXE_typeql-server");
const CLI: &str = env!("CARGO_BIN_EXE_typeql-lsp");

struct Fixture {
    project: TempProject,
    build: Build,
    config: Config,
    file: PathBuf,
    journal: Journal,
}

impl Fixture {
    fn new() -> Self {
        let project = TempProject::new("server-operation");
        let build = Build {
            commit: "commit".into(),
            tree: "tree".into(),
            sdk: "revision".into(),
            build_id: "build".into(),
        };
        let adapter = Path::new(CLI)
            .parent()
            .unwrap()
            .join("examples")
            .join(format!(
                "refresh_sqlite_faults{}",
                std::env::consts::EXE_SUFFIX
            ));
        assert!(
            adapter.exists(),
            "build app --example refresh_sqlite_faults before these tests"
        );
        let file = project.join("server.json");
        let json = json!({
            "project":"store", "profile":"sqlite",
            "scope":{"connection":"sqlite","role":"writer","policy":"all"},
            "repository":project.join("main.json"),"journal":project.join("typeql-server.sqlite"),
            "adapter":adapter, "listen":"127.0.0.1:0",
            "loaders":[{"token_env":"TQ_TEST_LOADER","sources":["raw.USERS"]}]
        });
        fs::write(&file, json.to_string()).unwrap();
        let config = Config::load(&file).unwrap();
        fs::write(&config.repository, serde_json::to_vec(&build).unwrap()).unwrap();
        let init = Command::new(SERVER)
            .arg("--config")
            .arg(&file)
            .arg("--init")
            .output()
            .unwrap();
        assert!(init.status.success(), "{init:?}");
        let journal = start(&config).unwrap();
        Self {
            project,
            build,
            config,
            file,
            journal,
        }
    }

    fn server(&self) -> Command {
        let mut command = Command::new(SERVER);
        command
            .arg("--config")
            .arg(&self.file)
            .env("TQ_TEST_LOADER", "x".repeat(32))
            .env_remove("TYPEQL_REFRESH_FAIL");
        command
    }

    fn plan(&self) -> RefreshPlan {
        let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        fs::write(
            self.project.join("typeql.json"),
            json!({"library":sdk}).to_string(),
        )
        .unwrap();
        fs::write(self.project.join("model.lua"), example::model()).unwrap();
        let scope = self.project.join("scope.json");
        fs::write(&scope, serde_json::to_vec(&self.config.scope).unwrap()).unwrap();
        let raw = self.project.join("raw.sqlite");
        let db = Connection::open(&raw).unwrap();
        history_fixture::schema(&db);
        db.execute("INSERT INTO USERS_V1 VALUES(1,91,1,'name')", [])
            .unwrap();
        history_fixture::manifest(&db, "USERS", 1, false, &[1]);
        let result = Command::new(CLI)
            .current_dir(&self.project)
            .args(["refresh", "dwh.USER_HISTORY", "--plan", "--scope"])
            .arg(scope)
            .arg("--run")
            .arg(&self.config.adapter)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_EXPLORER_AUTOSTART", "0")
            .env("TYPEQL_EDITOR_BRIDGE", "0")
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_REFRESH_SCOPE")
            .env_remove("TYPEQL_REFRESH_BATCHES")
            .env_remove("TYPEQL_REFRESH_FAIL")
            .env("TYPEQL_REFRESH_RAW", &raw)
            .env("TYPEQL_REFRESH_SQLITE", self.journal.path().unwrap())
            .env("TYPEQL_REFRESH_DELIVERY", "coordinated")
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        let plan: RefreshPlan = serde_json::from_value(report["plan"].clone()).unwrap();
        fs::write(
            self.project.join("plan.json"),
            serde_json::to_vec(&plan).unwrap(),
        )
        .unwrap();
        plan
    }

    fn request(&self, fail: &str) {
        // Isolate fault injection and SQLite supplier settings in a child
        // process. No mutable test-process environment or fake SQL runner.
        let marker = self.project.join("raw.adapter-fault");
        fs::write(&marker, fail).unwrap();
        let result = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "writer_process", "--nocapture"])
            .env("TQ_TEST_CONFIG", &self.file)
            .env("TYPEQL_REFRESH_RAW", self.project.join("raw.sqlite"))
            .env("TQ_TEST_WRITER_FAULT", fail)
            .env("TYPEQL_REFRESH_FAIL", "must-not-reach-adapter")
            .env_remove("TYPEQL_REFRESH_BATCHES")
            .env("TYPEQL_REFRESH_DELIVERY", "coordinated")
            .output()
            .unwrap();
        fs::remove_file(marker).unwrap();
        assert!(result.status.success(), "{result:?}");
    }
}

#[test]
fn writer_process() {
    let Some(file) = std::env::var_os("TQ_TEST_CONFIG") else {
        return;
    };
    let config = Config::load(Path::new(&file)).unwrap();
    let plan: RefreshPlan =
        serde_json::from_slice(&fs::read(config.journal.with_file_name("plan.json")).unwrap())
            .unwrap();
    let build = config.repository.main().unwrap();
    let journal = start(&config).unwrap();
    let db = Runner::new(&config, Some(&journal.path().unwrap())).unwrap();
    assert!(
        db.execute(&plan).is_err(),
        "an open or pinned generation requires a ticket"
    );
    if let Some(ticket) = Connection::open(&config.journal)
        .unwrap()
        .query_row(
            "SELECT max(ticket) FROM tq_server_operations WHERE cancelled",
            [],
            |r| r.get::<_, Option<String>>(0),
        )
        .unwrap()
    {
        let error = db.dispatch(&plan, &ticket).unwrap_err();
        assert!(
            error.contains("invalid or revoked server writer"),
            "{error}"
        );
    }
    let result = journal.execute(&build, &plan, &db);
    if std::env::var("TQ_TEST_WRITER_FAULT").unwrap().is_empty() {
        result.unwrap();
    } else {
        result.unwrap_err();
    }
}

fn count(path: &Path, sql: &str) -> i64 {
    Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap()
        .query_row(sql, [], |r| r.get(0))
        .unwrap()
}

#[test]
fn orphaned_writer_is_fenced_and_rolled_back_attempts_can_retry() {
    let f = Fixture::new();
    f.plan();
    f.request("before_commit");
    let journal = &f.config.journal;
    assert_eq!(
        count(
            journal,
            "SELECT count(*) FROM tq_server_operations WHERE cancelled"
        ),
        1
    );
    let path = f.journal.path().unwrap();
    f.request("");
    assert_eq!(count(&path, "SELECT count(*) FROM _tq_runs"), 1);
    assert_eq!(
        count(
            journal,
            "SELECT count(*) FROM tq_server_operations WHERE receipt IS NOT NULL"
        ),
        1
    );
}

#[test]
fn two_restarts_recover_the_same_committed_receipt_without_dispatch() {
    let f = Fixture::new();
    let plan = f.plan();
    assert_eq!(f.journal.active().unwrap(), None);
    f.request("after_commit_offline");
    let path = f.journal.path().unwrap();
    let pending =
        "SELECT count(*) FROM tq_server_operations WHERE receipt IS NULL AND NOT cancelled";
    assert_eq!(count(&f.config.journal, pending), 1);
    assert_eq!(count(&path, "SELECT count(*) FROM _tq_runs"), 1);
    assert!(f.journal.switch(None, &f.build, |_| Ok(())).is_err());
    // Recovery needs neither the old main export nor the supplier file.
    fs::rename(&f.config.repository, f.project.join("moved.json")).unwrap();
    fs::rename(f.project.join("raw.sqlite"), f.project.join("moved.sqlite")).unwrap();
    let mut a = f.server().arg("--check").spawn().unwrap();
    let mut b = f.server().arg("--check").spawn().unwrap();
    assert!(a.wait().unwrap().success());
    assert!(b.wait().unwrap().success());
    assert_eq!(count(&f.config.journal, pending), 0);
    let saved: String = Connection::open(&path)
        .unwrap()
        .query_row("SELECT receipt FROM _tq_runs", [], |r| r.get(0))
        .unwrap();
    let receipt: RefreshReceipt = serde_json::from_str(&saved).unwrap();
    let db = Runner::new(&f.config, Some(&path)).unwrap();
    assert_eq!(f.journal.execute(&f.build, &plan, &db).unwrap(), receipt);
    assert_eq!(count(&path, "SELECT count(*) FROM USER_HISTORY_CHANGES"), 1);
    assert_eq!(count(&path, "SELECT count(*) FROM _tq_runs"), 1);
    f.journal.switch(None, &f.build, |_| Ok(())).unwrap();
    assert_eq!(
        start(&f.config).unwrap().active().unwrap(),
        Some(f.build.clone())
    );
    assert!(f.journal.switch(None, &f.build, |_| Ok(())).is_err());
    let mut other = f.build.clone();
    other.commit.push('2');
    assert!(f.journal.execute(&other, &plan, &db).is_err());
    fs::rename(&path, f.project.join("unavailable.sqlite")).unwrap();
    assert!(!f.server().arg("--check").output().unwrap().status.success());
    assert!(f.journal.execute(&f.build, &plan, &db).is_err());
    assert!(!path.exists());
    Connection::open(&path).unwrap();
    assert!(!f.server().arg("--check").output().unwrap().status.success());
    assert!(f.journal.execute(&f.build, &plan, &db).is_err());
}

struct Service(Child);

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn listen(command: &mut Command) -> (Service, reqwest::blocking::Client, String) {
    let mut process = Service(command.stderr(Stdio::piped()).spawn().unwrap());
    let mut line = String::new();
    BufReader::new(process.0.stderr.as_mut().unwrap())
        .read_line(&mut line)
        .unwrap();
    let addr = line
        .trim()
        .strip_prefix("typeql-server listening on ")
        .unwrap();
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let url = |path: &str| format!("http://{addr}{path}");
    let status = || client.get(url("/readyz")).send().unwrap().status();
    for _ in 0..100 {
        if status().is_success() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(status().is_success());
    (process, client, format!("http://{addr}"))
}

#[test]
fn pending_refresh_with_offline_recovery_does_not_close_publication() {
    let f = Fixture::new();
    f.plan();
    f.request("after_commit_offline");
    let pending =
        "SELECT count(*) FROM tq_server_operations WHERE receipt IS NULL AND NOT cancelled";
    let marker = f.project.join("raw.adapter-fault");
    fs::write(&marker, "after_commit_offline").unwrap();
    let offline = || {
        let mut command = f.server();
        // Async admission reads the predecessor even when receipt recovery
        // is offline. Use the same accepted registry as the first writer.
        command
            .env("TYPEQL_REFRESH_RAW", f.project.join("raw.sqlite"))
            .env_remove("TYPEQL_REFRESH_BATCHES")
            .env_remove("TYPEQL_REFRESH_SCOPE");
        command
    };
    assert!(!offline().arg("--check").output().unwrap().status.success());
    assert_eq!(count(&f.config.journal, pending), 1);
    {
        let (_process, client, base) = listen(&mut offline());
        let request = json!({
            "source":"raw.USERS", "generation":"initial", "batch_id":2, "parts":[{"version":0,"schema_version":10,"expected_rows":0},
                     {"version":1,"schema_version":11,"expected_rows":1}]
        });
        let response = client
            .post(format!("{base}/api/v1/batches/publish"))
            .bearer_auth("x".repeat(32))
            .header("Prefer", "respond-async")
            .body(request.to_string())
            .send()
            .unwrap();
        assert_eq!(response.status(), 202);
        assert!(response.headers().contains_key("location"));
        assert_eq!(count(&f.config.journal, pending), 1);
    }
    fs::remove_file(marker).unwrap();
    assert!(f.server().arg("--check").output().unwrap().status.success());
    assert_eq!(count(&f.config.journal, pending), 0);
    let db = f.journal.path().unwrap();
    assert_eq!(count(&db, "SELECT count(*) FROM _tq_runs"), 1);
    assert_eq!(count(&db, "SELECT count(*) FROM USER_HISTORY_CHANGES"), 1);
}

#[test]
fn public_listener_has_no_service_api_and_requires_loader_credentials() {
    let f = Fixture::new();
    let (_process, client, base) = listen(&mut f.server());
    let url = |path: &str| format!("{base}{path}");
    let token = "x".repeat(32);
    for route in ["refresh", "data-tests", "deploy", "sql", "check"] {
        for bearer in [&token, "reader"] {
            let response = client
                .post(url(&format!("/api/v1/{route}")))
                .bearer_auth(bearer)
                .send()
                .unwrap();
            assert_eq!(response.status(), 404);
        }
    }
    let publish = || client.post(url("/api/v1/batches/publish"));
    assert_eq!(publish().send().unwrap().status(), 401);
    assert_eq!(
        publish().bearer_auth("reader").send().unwrap().status(),
        403
    );
    assert_ne!(
        publish()
            .bearer_auth(token)
            .body("{}")
            .send()
            .unwrap()
            .status(),
        200
    );
}

#[test]
fn configuration_rejects_mixed_scopes_and_unrecognised_fields() {
    let f = Fixture::new();
    let mut config = f.config.clone();
    config.scope.policy = "another".into();
    assert!(Journal::open(&config).is_err());
    config = f.config.clone();
    config.read_scope = Some(config.scope.clone());
    assert!(config.validate().is_err());
    config.read_scope = None;
    config.project.clear();
    assert!(config.validate().is_err());
    let mut bad = serde_json::to_value(&f.config).unwrap();
    bad["admin"] = json!(true);
    assert!(serde_json::from_value::<Config>(bad).is_err());
    let mut other = f.config.clone();
    other.journal = f.project.join("other.sqlite");
    assert!(Journal::open(&other).is_err());
    other.profile = typeql_protocol::refresh::SchemaProfile::Snowflake;
    assert!(Journal::open(&other).is_err());
    assert!(!f
        .server()
        .arg("--check")
        .env_remove("TQ_TEST_LOADER")
        .output()
        .unwrap()
        .status
        .success());
}

/// Interrupt after the journal commit, immediately before sending Execute.
/// While the first instance is alive another instance may probe but cannot
/// reclaim the in-flight ticket or switch the generation.
#[test]
fn live_writer_is_not_cancelled_and_crash_before_dispatch_can_be_recovered() {
    struct Interrupted<'a> {
        fixture: &'a Fixture,
        database: &'a Runner,
    }
    impl Database for Interrupted<'_> {
        fn path(&self) -> &Path {
            self.database.path()
        }
        fn execute(&self, _: &RefreshPlan) -> Result<RefreshReceipt> {
            unreachable!()
        }
        fn recover(&self, _: &RefreshPlan) -> Result<(RefreshPlan, RefreshReceipt)> {
            unreachable!()
        }
        fn dispatch(&self, _: &RefreshPlan, _: &str) -> Result<RefreshReceipt> {
            let f = self.fixture;
            assert!(f.server().arg("--check").output().unwrap().status.success());
            assert!(f.journal.switch(None, &f.build, |_| Ok(())).is_err());
            assert_eq!(
                count(
                    &f.config.journal,
                    "SELECT count(*) FROM tq_server_operations WHERE NOT cancelled"
                ),
                1
            );
            panic!("simulated crash before sending Execute")
        }
    }

    let f = Fixture::new();
    let plan = f.plan();
    let db = Runner::new(&f.config, Some(&f.journal.path().unwrap())).unwrap();
    let interrupted = Interrupted {
        fixture: &f,
        database: &db,
    };
    let panic =
        std::panic::catch_unwind(|| f.journal.execute(&f.build, &plan, &interrupted)).unwrap_err();
    assert_eq!(
        panic.downcast_ref::<&str>(),
        Some(&"simulated crash before sending Execute")
    );
    assert!(start(&f.config).unwrap().recover(&db).is_err());
    assert_eq!(
        count(
            &f.config.journal,
            "SELECT count(*) FROM tq_server_operations WHERE cancelled"
        ),
        1
    );
    f.request("");
    assert_eq!(count(db.path(), "SELECT count(*) FROM _tq_runs"), 1);
}

#[test]
fn github_stop_survives_daemon_restart_before_listen_without_network() {
    let f = Fixture::new();
    let mut config = serde_json::to_value(&f.config).unwrap();
    config["github"] = json!({
        "repository":"owner/repo","repository_id":5,"app_id":6,"installation_id":7,"bot_id":8,
        "private_key":f.project.join("absent.pem"), "project_tests":f.project.join("tests"),
        "approvers":[12]
    });
    fs::write(&f.file, config.to_string()).unwrap();
    let stop = json!({
        "project":"store","repository_id":5,"app_id":6,"trusted":f.build,
        "stopped":"a".repeat(40),"last":null,"pending":null,"admitted":{},"published":0
    });
    let path = f.project.join(".github.json");
    fs::write(&path, stop.to_string()).unwrap();
    for args in [
        vec![],
        vec!["--check"],
        vec!["--once"],
        vec!["--deploy-once"],
    ] {
        let out = f.server().args(args).output().unwrap();
        let error = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{error}");
        assert!(error.contains("unauthorized main update"), "{error}");
        assert!(!error.contains("listening on"));
        assert_eq!(fs::read_to_string(&path).unwrap(), stop.to_string());
    }
}

#[test]
fn normal_start_cannot_recreate_a_missing_journal() {
    let f = Fixture::new();
    assert!(f
        .server()
        .arg("--status")
        .output()
        .unwrap()
        .status
        .success());
    assert!(!f.server().arg("--init").output().unwrap().status.success());
    fs::rename(&f.config.journal, f.project.join("saved.sqlite")).unwrap();
    assert!(Journal::open(&f.config).is_err());
    assert!(!f.server().arg("--check").output().unwrap().status.success());
    assert!(!f.server().arg("--init").output().unwrap().status.success());
    assert!(!f.config.journal.exists());
}

#[test]
fn server_reports_its_embedded_package() {
    use typeql_lsp::workspace::Workspace;
    for (flag, value) in [
        ("--sdk-revision", Workspace::BUILD_REVISION),
        ("--sdk-checksums", Workspace::BUILD_CHECKSUMS),
    ] {
        let reply = Command::new(SERVER).arg(flag).output().unwrap();
        assert!(reply.status.success());
        assert_eq!(
            String::from_utf8(reply.stdout).unwrap().trim(),
            value.unwrap_or_default()
        );
    }
}
