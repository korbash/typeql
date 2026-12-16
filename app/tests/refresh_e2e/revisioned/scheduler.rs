//! The adapter and server run in new processes for each reconciliation.
//! Only durable registry rows, receipts and server intent survive.
use super::{model, publish, raw, Cut, Deleted, Live};
use rusqlite::Connection;
use serde_json::Value;
use std::{fs, path::Path, process::Command};
use typeql_lsp::server::{Build, Config, Journal};

use std::sync::Arc;
use typeql_lsp::{
    model_builder::ModelBuilder,
    server::{
        pinned_generation,
        scheduler::{self, ActiveRelease},
        Result,
    },
    workspace::Workspace,
};

struct Fixture;
impl ActiveRelease for Fixture {
    fn current(&self, tx: &rusqlite::Transaction<'_>) -> Result<Option<(Build, String)>> {
        let id = pinned_generation(tx)?;
        Ok(Journal::current(tx)?.map(|build| (build, id)))
    }

    fn model(&self, config: &Config, build: &Build) -> Result<Arc<ModelBuilder>> {
        let dir = config.repository.parent().unwrap().join(&build.tree);
        ModelBuilder::shared(Workspace::load(&dir)?)
    }
}

fn child(file: &Path) {
    let config = Config::load(file).unwrap();
    let result = if let Ok(target) = std::env::var("TYPEQL_TEST_REFRESH_TARGET") {
        serde_json::to_value(scheduler::run_explicit(&config, &target, &Fixture).unwrap()).unwrap()
    } else {
        let tasks = scheduler::tick(&config, &Fixture).unwrap();
        assert!(tasks.iter().all(|t| t.error.is_none()), "{tasks:?}");
        serde_json::to_value(tasks).unwrap()
    };
    fs::write(file.with_extension("result"), result.to_string()).unwrap();
}

fn sale_with_live_buyer() -> (super::Case, super::Run) {
    // Checking a live buyer also checks incoming references on USER_HISTORY.
    // Both initial snapshots are ready and DEAL_HISTORY sorts first.
    let source = model().replace(r#""buyer", identity.User"#, r#""buyer", shop.User"#);
    assert_ne!(source, model());
    let c = raw(&source);
    let users = c.run("USER_HISTORY", &[]);
    assert!(users
        .plan
        .check_reads
        .iter()
        .any(|(address, _)| address.table == "DEAL_HISTORY"));
    publish(
        &c,
        "DEALS",
        1,
        "snapshot",
        false,
        &[Live(17, 10, 1, 7, Some(100), "paid")],
    );
    let original = c.run("DEAL_HISTORY", &[]);
    (c, original)
}

#[test]
fn deleting_a_current_buyer_rechecks_incoming_references_before_commit() {
    let (c, _) = sale_with_live_buyer();
    let before = super::rows(&c.dwh, "PRAGMA data_version");
    publish(&c, "USERS", 2, "delta", false, &[Deleted(7, 2)]);
    let error = c.reject("USER_HISTORY", None);
    assert!(error.to_ascii_uppercase().contains("BUYER"), "{error}");
    assert_eq!(super::rows(&c.dwh, "PRAGMA data_version"), before);
}

#[test]
fn lost_wakeup_offline_commit_and_prefixes_recover_without_rolling_back_current() {
    // A child process isolates adapter environment and loses all daemon memory.
    if let Some(path) = std::env::var_os("TYPEQL_TEST_SCHEDULER_CONFIG") {
        return child(Path::new(&path));
    }
    let (mut c, original) = sale_with_live_buyer();
    for target in ["DEALS", "BUYER_TOTALS"] {
        c.run(target, &[]);
    }
    let release = c.invoke_refresh("--verify-release", &[], None);
    assert!(release.status.success(), "{release:?}");
    let release: Value = serde_json::from_slice(&release.stdout).unwrap();
    let dir = Path::new(c.dwh.path().unwrap())
        .parent()
        .unwrap()
        .to_path_buf();
    let build = Build {
        commit: "main".into(),
        tree: dir.file_name().unwrap().to_str().unwrap().into(),
        sdk: "test".into(),
        build_id: release["build"].as_str().unwrap().into(),
    };
    let binary = Path::new(env!("CARGO_BIN_EXE_typeql-server"));
    let config: Config = serde_json::from_value(serde_json::json!({
        "project":"test",
        "profile":typeql_protocol::refresh::SchemaProfile::Sqlite,
        "scope":release["scope"],
        "repository":dir.parent().unwrap().join("main.json"),
        "journal":dir.join("typeql-server.sqlite"),
        "adapter":binary
            .parent()
            .unwrap()
            .join("examples")
            .join(format!("refresh_sqlite{}", std::env::consts::EXE_SUFFIX)),
        "listen":"127.0.0.1:0"
    }))
    .unwrap();
    fs::write(
        dir.join("server.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    Journal::initialize(&config).unwrap();
    let journal = Journal::open(&config).unwrap();
    journal.pin_main(&build).unwrap();
    let db = journal.path().unwrap();
    c.dwh = Connection::open(db).unwrap();
    let run = |target: Option<&str>, failure: Option<&str>| {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.arg("--exact")
            .arg(std::thread::current().name().unwrap())
            .env("TYPEQL_TEST_SCHEDULER_CONFIG", dir.join("server.json"))
            .env_remove("TYPEQL_TEST_REFRESH_TARGET")
            .env("TYPEQL_REFRESH_RAW", dir.join("raw.db"))
            .env("TYPEQL_REFRESH_MAX_BATCHES", "1")
            .env("TYPEQL_REFRESH_DELIVERY", "coordinated")
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_REFRESH_BATCHES")
            .env_remove("TYPEQL_REFRESH_FAIL");
        if let Some(target) = target {
            cmd.env("TYPEQL_TEST_REFRESH_TARGET", target);
        }
        if let Some(failure) = failure {
            cmd.env("TYPEQL_REFRESH_FAIL", failure);
        }
        let result = cmd.output().unwrap();
        assert_eq!(result.status.success(), failure.is_none(), "{result:?}");
        if failure.is_some() {
            return Value::Null;
        }
        serde_json::from_slice(&fs::read(dir.join("server.result")).unwrap()).unwrap()
    };
    let bootstrap = run(None, None);
    let sources = bootstrap.as_array().unwrap();
    assert_eq!(sources.len(), 2);
    assert_eq!(sources[0]["target"], "dwh.USER_HISTORY");
    assert_eq!(sources[1]["target"], "dwh.DEAL_HISTORY");
    assert!(sources.iter().all(|t| t["queued_batches"] == 0));
    assert!(journal.active().unwrap().is_none());
    journal.switch(None, &build, |_| Ok(())).unwrap();
    let first = run(None, None);
    let status = |tasks: &Value, name: &str| {
        tasks
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["target"] == name)
            .unwrap()
            .clone()
    };
    let totals = status(&first, "dwh.BUYER_TOTALS");
    assert_eq!(
        totals["deadline"].as_u64().unwrap(),
        totals["completed_at"].as_u64().unwrap() + 3600
    );
    assert!(status(&first, "dwh.DEALS")["completed_at"].is_null());
    run(Some("dwh.DEALS"), None);
    Cut::read(&c.raw, 1).unwrap().check_current(&c);

    // A real subprocess launch failure is persisted on the current cut.
    // The following restarts must respect the stored verification interval.
    let mut checks = config.clone();
    checks.data_tests = Some(dir.join("missing-data-tests"));
    checks.data_tests_every = Some(3600);
    fs::write(
        dir.join("server.json"),
        serde_json::to_vec(&checks).unwrap(),
    )
    .unwrap();
    run(None, None);
    let checked = typeql_lsp::server::status(&checks).unwrap();
    let report = &checked["scheduler"]["verification"];
    assert_eq!(report["outcome"], "error");
    assert!(report["run_id"].is_null());
    assert_eq!(report["build_id"], build.build_id);
    assert!(!report["slice_id"].as_str().unwrap().is_empty());

    // No HTTP notification. Publish a delete and two delayed revisions.
    publish(&c, "DEALS", 2, "delta", false, &[Deleted(17, 20)]);
    for (batch, revision) in [(3, 15), (4, 18)] {
        publish(
            &c,
            "DEALS",
            batch,
            "delta",
            false,
            &[Live(17, revision, 2, 7, Some(0), "paid")],
        );
    }
    run(None, Some("after_commit_offline"));
    let count = || {
        c.dwh
            .query_row("SELECT count(*) FROM DEAL_HISTORY", [], |row| {
                row.get::<_, u64>(0)
            })
            .unwrap()
    };
    assert_eq!(count(), 2);
    let resumed = run(None, None);
    assert_eq!(status(&resumed, "dwh.DEAL_HISTORY")["queued_batches"], 0);
    assert_eq!(
        status(&resumed, "dwh.BUYER_TOTALS")["deadline"],
        totals["deadline"]
    );
    assert_eq!(count(), 4);
    let plan = |target: &str| {
        c.dwh
            .query_row(
                "SELECT plan_id FROM _tq_heads WHERE address=?",
                [target],
                |r| r.get::<_, String>(0),
            )
            .unwrap()
    };
    let history = plan("DEAL_HISTORY");
    run(Some("dwh.DEALS"), None);
    let full = Cut::read(&c.raw, 4).unwrap();
    full.check_current(&c);
    full.check_history(&c, super::generation(&original, 1));
    assert_eq!(history, plan("DEAL_HISTORY"));
    // A disconnected refresh cannot change the prior deadline.
    run(Some("dwh.BUYER_TOTALS"), Some("before_commit"));
    assert_eq!(totals["plan_id"], plan("BUYER_TOTALS"));
    let latest = typeql_lsp::server::status(&config).unwrap();
    let release_id = journal.transaction(pinned_generation).unwrap();
    for outcome in ["last_success", "last_failure"] {
        assert_eq!(latest[outcome]["build_id"], build.build_id);
        assert_eq!(latest[outcome]["release_id"], release_id);
    }
    let blocked = status(&latest["scheduler"]["tasks"], "dwh.BUYER_TOTALS");
    assert!(blocked["error"].is_string());
    assert_eq!(blocked["deadline"], totals["deadline"]);
    assert_eq!(blocked["plan_id"], totals["plan_id"]);
    assert_eq!(&latest["scheduler"]["verification"], report);
    let attempts = journal
        .transaction(|tx| {
            tx.query_row(
                "SELECT count(*) FROM tq_server_checks WHERE candidate=0",
                [],
                |row| row.get::<_, u64>(0),
            )
            .map_err(|e| e.to_string())
        })
        .unwrap();
    assert_eq!(attempts, 1);
}
