//! S6 on a temporary SDK installation. The fixture emulates the consumer
//! repository. The loader, readers, refresh and data checks use their real APIs.
use super::*;
use crate::{
    server::{
        self,
        deploy::{Phase, Proposal, PullRequests, Queue, Report, Review},
    },
    web::{self, settings::Settings},
    workspace::Workspace,
};
use reqwest::blocking::Client;
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::HashMap,
    time::{Duration, Instant},
};
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy)]
enum Tables {
    HistoryOnly,
    Mart,
    CheckedMart,
}

fn project_files(path: &Path, bonus: i64, tables: Tables) -> Result<()> {
    let sdk = PathBuf::from(std::env::var_os("TYPEQL_RELEASE_TEST_SDK").ok_or("missing SDK")?);
    let revision = Workspace::BUILD_REVISION.ok_or("missing embedded revision")?;
    fs::create_dir(path).map_err(error)?;
    fs::write(path.join("typeql.json"), json!({
        "library":sdk, "sdk":{"version":env!("CARGO_PKG_VERSION"),"revision":revision,"source":"fixture"}
    }).to_string()).map_err(error)?;
    let history = include_str!("../../../../../docs/materialization-refresh.md")
        .split_once("```lua history\n")
        .unwrap()
        .1;
    let (users, rest) = history.split_once("local DealState =").unwrap();
    let table = rest
        .split_once("local U = history.User")
        .unwrap()
        .1
        .split_once("local H = history.Deal")
        .unwrap()
        .0;
    let mut lua = format!(
        r#"{users}local U = history.User{table}
local User = shop.User
local value = User.id + {bonus}
local key = User.name
local Codes = key:image{{"name"}}
Codes.code = value:max{{by = key}}
shop.Codes = Codes
"#
    );
    if !matches!(tables, Tables::HistoryOnly) {
        lua.push_str(
            r#"
local current = User:materialized_as {
    database = "dwh", table = "USERS", refresh = {mode = "full"}
}
current.ID = User.id
current.NAME = User.name
dwh.USERS = current
local codes = Codes:materialized_as {
    database = "dwh", table = "USER_CODES", refresh = {mode = "full"}
}
codes.NAME = Codes.name
codes.CODE = Codes.code
dwh.USER_CODES = codes
"#,
        );
    }
    if matches!(tables, Tables::CheckedMart) {
        // The supplier publishes (91,93) by ID. The managed mart groups
        // by name, so it cannot substitute the control table for a calculation.
        lua.push_str(
            r#"
local control = User.id:image{"check_id"}
control.check_value = value:max{by = User.id}
shop.Control = control
local check = control:materialized_as {database = "raw", table = "REFERENCE_CODES"}
check.ID = control.check_id
check.CODE = control.check_value
dwh.REFERENCE_CODES = check
"#,
        );
    }
    lua.push_str("return Codes:with_namespace(shop:only{\"name\", \"code\"})\n");
    fs::write(path.join("model.lua"), lua).map_err(error)?;
    Workspace::load(path)?.lock(false)?;
    Ok(())
}

// Keep the owner processes tied to the fixture even on a failed assertion.
#[derive(Default)]
struct Projects(Vec<Workspace>);

impl Drop for Projects {
    fn drop(&mut self) {
        for project in &self.0 {
            if let Err(message) = crate::workspace_owner::stop(project) {
                eprintln!("failed to stop fixture owner: {message}");
            }
        }
    }
}

impl Projects {
    fn export(&mut self, i: &Installation, commit: &str, bonus: i64) -> Result<Build> {
        let path = i.root.join(commit);
        project_files(
            &path,
            bonus,
            if commit == "main1" {
                Tables::Mart
            } else {
                Tables::CheckedMart
            },
        )?;
        let tree = tree_digest(&path)?;
        let export = i.root.join(&tree);
        fs::rename(path, &export).map_err(error)?;
        self.0.push(Workspace::load(&project::working_copy(
            &i.config, &export, &tree,
        )?)?);
        attest(&export, commit, &i.config)
    }
}

struct Repository<'a> {
    config: &'a Config,
    approved: RefCell<Proposal>,
    events: RefCell<Vec<Phase>>,
}

impl ConsumerRepository for Repository<'_> {
    fn main(&self) -> Result<Build> {
        self.config.repository.main()
    }
}

impl PullRequests for Repository<'_> {
    fn approved(&self, number: u64) -> Result<Option<Proposal>> {
        let p = self.approved.borrow();
        Ok((number == p.number && self.main()? == p.base).then(|| p.clone()))
    }
    fn review(&self, p: &Proposal) -> Result<Review> {
        let main = self.main()?;
        Ok(if *self.approved.borrow() != *p {
            Review::Changed
        } else if main == p.merge {
            Review::Merged
        } else if main == p.base {
            Review::Current
        } else {
            Review::Changed
        })
    }
    fn merge_if_current(&self, p: &Proposal) -> Result<()> {
        assert_eq!(self.review(p)?, Review::Current);
        let file = self.config.repository.with_extension("pending");
        fs::write(&file, serde_json::to_vec(&p.merge).map_err(error)?).map_err(error)?;
        fs::rename(file, &self.config.repository).map_err(error)
    }
    fn project_tests(&self, p: &Proposal) -> Result<String> {
        // A project-level contract on the checked merge export. No scripts
        // or database access are needed to check the required publications.
        let model = model(self.config, &p.merge)?;
        let request = request(self.config, &model, None)?;
        assert_eq!(request.build, p.merge.build_id);
        assert_eq!(request.targets.len(), 3);
        for table in ["USERS", "USER_HISTORY", "USER_CODES"] {
            let address = &request.targets[&format!("dwh.{table}")];
            assert_eq!(address.database, "dwh");
            assert_eq!(address.table, table);
        }
        Ok(fingerprint(&(p, request)))
    }
    fn publish(&self, _: i64, report: &Report) -> Result<()> {
        self.events.borrow_mut().push(report.phase);
        Ok(())
    }
}

struct Reader {
    url: String,
    token: String,
    request: Value,
}

impl Reader {
    fn start(
        i: &Installation,
        projects: &mut Projects,
        client: &Client,
        runtime: &Runtime,
        name: &str,
        bonus: i64,
        tables: Tables,
    ) -> Result<Self> {
        let path = i.root.join(name);
        project_files(&path, bonus, tables)?;
        projects.0.push(Workspace::load(&path)?);
        let settings = Settings::with_environment(
            &path,
            HashMap::from([
                (
                    "TYPEQL_READ_SCOPE".into(),
                    serde_json::to_string(&i.config.read_scope).unwrap(),
                ),
                (
                    "TYPEQL_READ_SQLITE".into(),
                    i.config.journal.display().to_string(),
                ),
            ]),
        )
        .map_err(error)?;
        let listener = runtime
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .map_err(error)?;
        let url = format!("http://{}/api", listener.local_addr().unwrap());
        let token = fingerprint(&name);
        let backend =
            web::Snowflake::new(settings.snowflake.clone(), &settings.execution).map_err(error)?;
        let (ready, started) = std::sync::mpsc::channel();
        runtime.spawn(web::serve_owned(
            listener,
            settings,
            backend,
            CancellationToken::new(),
            Some(ready),
            token.clone(),
        ));
        started
            .recv_timeout(Duration::from_secs(30))
            .map_err(error)??;
        let mut reader = Self {
            url,
            token,
            request: json!({"selector":{"path":"model.lua"},"parameters":{}}),
        };
        let preview = reader.post(client, "compile")?;
        assert!(preview["generation"].is_string(), "{preview}");
        reader.request["generation"] = preview["generation"].clone();
        Ok(reader)
    }
    fn post(&self, client: &Client, operation: &str) -> Result<Value> {
        let reply = client
            .post(format!("{}/{operation}", self.url))
            .header("x-typeql-token", &self.token)
            .json(&self.request)
            .send()
            .map_err(error)?;
        let status = reply.status();
        let data = reply.json::<Value>().map_err(error)?;
        assert_eq!(status, 200, "{operation}: {data}");
        Ok(data)
    }
    fn check(
        &self,
        client: &Client,
        opened: &Opened,
        name: &str,
        code: i64,
        source: Option<&str>,
    ) -> Result<()> {
        // Reuse the same local preview on both sides of the pointer switch.
        let result = self.post(client, "execute")?;
        assert_eq!(result["release"], opened.manifest.release);
        assert_eq!(result["commit"], opened.build.commit);
        let sql = result["executedSql"].as_str().unwrap();
        assert!(sql.contains(&opened.generation), "{result}");
        if let Some(table) = source {
            assert!(sql.contains(table), "{result}");
        }
        assert_eq!(result["rowCount"], 1, "{result}");
        let cell = |field: &str| {
            let pos = result["columns"]
                .as_array()
                .unwrap()
                .iter()
                .position(|c| c["name"] == field)
                .unwrap_or_else(|| panic!("{field}: {result}"));
            &result["rows"][0][pos]
        };
        assert_eq!(cell("name"), name);
        assert_eq!(cell("code"), code);
        Ok(())
    }
}

fn wait_for(what: &str, mut check: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !check() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn check_cut(i: &Installation, opened: &Opened, batch: u64) -> Result<()> {
    use typeql_protocol::refresh::RefreshReceipt;
    let db = Connection::open_with_flags(
        generation(&i.config, &opened.generation)?,
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(error)?;
    let receipt = |table: &str| -> RefreshReceipt {
        let saved: String = db
            .query_one(
                "SELECT receipt FROM _tq_heads JOIN _tq_runs USING(plan_id) WHERE address=?",
                [table],
                |r| r.get(0),
            )
            .unwrap();
        let receipt: RefreshReceipt = serde_json::from_str(&saved).unwrap();
        assert!(opened.snapshot.heads.contains(&receipt));
        assert_eq!(receipt.scope, i.config.scope);
        receipt
    };
    let history = receipt("USER_HISTORY");
    let current = receipt("USERS");
    let mart = receipt("USER_CODES");
    let source = &history.positions[0];
    assert_eq!(source.address.scan(), "raw.USERS");
    assert_eq!(source.version, batch);
    assert!(current.positions.contains(&history.publication));
    assert!(mart
        .positions
        .iter()
        .chain(&mart.ancestors)
        .any(|p| p == &history.publication));
    assert_ne!(mart.plan_id, history.plan_id);
    let rows = db
        .prepare("SELECT id,revision,NAME,BATCH_ID FROM USER_HISTORY ORDER BY id,revision")
        .map_err(error)?
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })
        .map_err(error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(error)?;
    let mut expected = vec![(91, 3, Some("Ada".to_owned()), 1)];
    if batch == 2 {
        expected.extend([
            (91, 2, Some("Early".to_owned()), 2),
            (91, 5, Some("Grace".to_owned()), 2),
            (92, 1, Some("Removed".to_owned()), 2),
            (92, 2, None, 2),
        ]);
        expected.sort();
    }
    assert_eq!(rows, expected);
    let (name, code) = if batch == 1 {
        ("Ada", 92)
    } else {
        ("Grace", 93)
    };
    let user: (i64, String) = db
        .query_one("SELECT ID,NAME FROM USERS", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .map_err(error)?;
    assert_eq!(user, (91, name.to_owned()));
    let row: (String, i64) = db
        .query_one("SELECT NAME,CODE FROM USER_CODES", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .map_err(error)?;
    assert_eq!(row, (name.to_owned(), code));
    Ok(())
}

#[test]
#[ignore = "run app/tests/support/release_fixture.sh with the pinned SDK and real SQLite executors"]
fn publish_and_deploy_with_two_branches() -> Result<()> {
    let mut i = Installation::with_real_executors()?;
    let mut projects = Projects::default();
    i.config.loaders.push(server::Loader {
        token_env: "TYPEQL_SUITE_TOKEN".into(),
        sources: vec!["raw.USERS".into()],
    });
    let token = std::env::var("TYPEQL_SUITE_TOKEN").map_err(error)?;
    let raw =
        Connection::open(std::env::var_os("TYPEQL_REFRESH_RAW").ok_or("missing fixture database")?)
            .map_err(error)?;
    producer::schema(&raw);
    raw.execute_batch(
        "INSERT INTO USERS_V1 VALUES(1,91,3,'Ada');
         CREATE TABLE REFERENCE_CODES(ID INTEGER NOT NULL, CODE INTEGER NOT NULL);
         INSERT INTO REFERENCE_CODES VALUES(91,93)",
    )
    .map_err(error)?;

    let base = projects.export(&i, "main1", 1)?;
    fs::write(&i.config.repository, serde_json::to_vec(&base).unwrap()).map_err(error)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .map_err(error)?;
    i.config.listen = std::net::TcpListener::bind("127.0.0.1:0")
        .map_err(error)?
        .local_addr()
        .map_err(error)?;
    let url = format!("http://{}", i.config.listen);
    let service = runtime.spawn(server::serve(
        i.config.clone(),
        server::batches::Publisher::new(i.config.clone()),
    ));
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(error)?;
    wait_for("the loader listener", || {
        assert!(!service.is_finished(), "loader stopped during startup");
        client
            .get(format!("{url}/readyz"))
            .send()
            .is_ok_and(|r| r.status().is_success())
    });
    let publish = |batch: u64| -> Result<Value> {
        let (deleted, live) = if batch == 1 { (0, 1) } else { (1, 3) };
        let body = json!({"source":"raw.USERS","generation":"initial","batch_id":batch,"parts":[{"version":0,"schema_version":10,"expected_rows":deleted},
                     {"version":1,"schema_version":11,"expected_rows":live}]});
        let response = client
            .post(format!("{url}/api/v1/batches/publish"))
            .bearer_auth(&token)
            .json(&body)
            .send()
            .map_err(error)?;
        let status = response.status();
        let reply = response.json::<Value>().map_err(error)?;
        assert_eq!(status, 200, "{reply}");
        assert_eq!(reply["status"], "published");
        assert_eq!(reply["batch_id"], batch);
        assert_eq!(reply["rows"], deleted + live);
        Ok(reply)
    };
    // Publication commits the history head directly. The scheduler skips
    // ingest and its operation journal cannot attest a loader receipt.
    let intake = |batch: u64| -> Result<String> {
        i.journal.transaction(|tx| {
            let db = Connection::open_with_flags(
                generation(&i.config, &pinned_generation(tx)?)?,
                OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .map_err(error)?;
            let body: String = db
                .query_one(
                    "SELECT receipt FROM _tq_heads JOIN _tq_runs USING(plan_id)
                 WHERE address='USER_HISTORY'",
                    [],
                    |r| r.get(0),
                )
                .map_err(error)?;
            let receipt: typeql_protocol::refresh::RefreshReceipt =
                serde_json::from_str(&body).map_err(error)?;
            assert_eq!(receipt.scope, i.config.scope);
            assert_eq!(receipt.definition.target, "dwh.USER_HISTORY");
            assert_eq!(receipt.positions.len(), 1);
            assert_eq!(receipt.positions[0].address.scan(), "raw.USERS");
            assert_eq!(receipt.positions[0].version, batch);
            Ok(receipt.plan_id)
        })
    };
    let snapshot = publish(1)?;
    intake(1)?;
    assert_eq!(i.journal.transaction(active)?, None);
    let first = Releases {
        config: &i.config,
        journal: &i.journal,
        repository: i.config.repository.as_path(),
    }
    .open_first()?;
    check_cut(&i, &first, 1)?;
    let old = Reader::start(&i, &mut projects, &client, &runtime, "old", 1, Tables::Mart)?;
    let feature = Reader::start(
        &i,
        &mut projects,
        &client,
        &runtime,
        "feature",
        2,
        Tables::HistoryOnly,
    )?;
    old.check(&client, &first, "Ada", 92, Some("USER_CODES"))?;
    feature.check(&client, &first, "Ada", 93, Some("USER_HISTORY"))?;

    let proposal = |build: Build| Proposal {
        number: 7,
        base: base.clone(),
        head: format!("head-{}", build.commit),
        merge: build,
    };
    let repo = Repository {
        config: &i.config,
        approved: RefCell::new(proposal(projects.export(&i, "bad", 3)?)),
        events: RefCell::default(),
    };
    let queue = Queue {
        config: &i.config,
        journal: &i.journal,
        repository: &repo,
    };
    let step = |phase: Phase| -> Result<Report> {
        let report = queue.step()?.ok_or("missing deploy report")?;
        assert_eq!(report.phase, phase, "{report:?}");
        if phase != Phase::Rejected {
            assert_eq!(report.diagnostic, None, "{report:?}");
        }
        Ok(report)
    };
    let last_check = |build: &Build, expected: Value| -> Result<scheduler::CheckReport> {
        i.journal.transaction(|tx| {
            let (saved, baseline, acceptance): (String, String, String) = tx
                .query_row(
                    "SELECT report,baseline,acceptance FROM tq_server_checks
                WHERE build_id=? AND candidate ORDER BY id DESC LIMIT 1",
                    [&build.build_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .map_err(error)?;
            let baseline: typeql_core::statistics::verification::FullVerification =
                serde_json::from_str(&baseline).map_err(error)?;
            let acceptance: Value = serde_json::from_str(&acceptance).map_err(error)?;
            let check = baseline
                .manifest
                .checks
                .iter()
                .find(|c| {
                    c.kind == typeql_core::statistics::CheckKind::Aggregate
                        && c.guarantee.contains("REFERENCE_CODES")
                })
                .expect("independent control aggregate");
            assert_eq!(
                acceptance["checks"][&check.id], expected,
                "{}",
                check.guarantee
            );
            serde_json::from_str(&saved).map_err(error)
        })
    };
    let rejected = queue.enqueue(7)?;
    assert_eq!(step(Phase::Preparing)?.initial_inputs["raw.USERS"], 1);
    raw.execute_batch(
        "INSERT INTO USERS_V1 VALUES
        (2,91,5,'Grace'),(2,91,2,'Early'),(2,92,1,'Removed');
        INSERT INTO USERS_DELETED VALUES(2,92,2)",
    )
    .map_err(error)?;
    let delta = publish(2)?;
    intake(2)?;
    let failed = step(Phase::Rejected)?;
    assert_eq!(failed, queue.report(rejected)?);
    assert!(
        failed
            .diagnostic
            .as_deref()
            .is_some_and(|s| s.contains("required data checks failed (Violation)")),
        "{failed:?}"
    );
    assert_eq!(
        last_check(
            &repo.approved.borrow().merge,
            json!({"status":"fail","violations":1})
        )?
        .outcome,
        scheduler::CheckOutcome::Violation
    );
    assert!(failed.intent.is_none());
    assert_eq!(repo.main()?, base);
    assert_eq!(i.journal.transaction(active)?, Some(first.clone()));

    let fixed = projects.export(&i, "fixed", 2)?;
    *repo.approved.borrow_mut() = proposal(fixed.clone());
    let corrected = queue.enqueue(7)?;
    assert_eq!(step(Phase::Preparing)?.initial_inputs["raw.USERS"], 2);
    let verified = step(Phase::Verified)?;
    let plan = verified.plan.as_ref().unwrap();
    assert!(
        plan.affected.iter().any(|name| name == "dwh.USER_CODES"),
        "{plan:?}"
    );
    let intent = verified.intent.as_ref().unwrap();
    assert_eq!(intent.inputs["raw.USERS"], 2);
    assert!(!intent.reused);
    assert_eq!(repo.main()?, base);
    assert_eq!(i.journal.transaction(active)?, Some(first.clone()));
    step(Phase::Verified)?; // merge under the writer fence
    let completed = step(Phase::Deployed)?;
    assert_eq!(completed, queue.report(corrected)?);
    assert_eq!(repo.main()?, fixed);
    assert!(queue.step()?.is_none());
    let current = i.journal.transaction(active)?.unwrap();
    assert_eq!(current.build, fixed);
    let check = last_check(&fixed, json!({"status":"pass","violations":0}))?;
    assert_eq!(check.outcome, scheduler::CheckOutcome::Passed);
    assert_eq!(check.run_id.as_ref(), Some(&current.run_id));
    assert_eq!(check.slice_id, current.slice_id);
    assert_eq!(current.run_id, intent.data_run);
    assert_eq!(current.slice_id, intent.slice_id);
    assert_eq!(current.manifest.release, intent.release);
    assert_ne!(current.generation, first.generation);
    check_cut(&i, &current, 2)?;
    // The new mart no longer implements the old formula. Either the
    // compatible current table or the full history can still supply it.
    old.check(&client, &current, "Grace", 92, None)?;
    feature.check(&client, &current, "Grace", 93, Some("USER_HISTORY"))?;
    let before_replay = intake(2)?;
    assert_eq!(publish(1)?, snapshot);
    assert_eq!(publish(2)?, delta);
    assert_eq!(intake(2)?, before_replay);
    assert_eq!(
        raw.query_one("SELECT count(*) FROM _tq_published", [], |r| r
            .get::<_, usize>(0))
            .map_err(error)?,
        2
    );
    assert!(repo.events.borrow().contains(&Phase::Rejected));
    assert_eq!(repo.events.borrow().last(), Some(&Phase::Deployed));
    Ok(())
}
