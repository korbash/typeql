//! Exercise the real saved builder, alternative planner and SQLite printer.
//! Only the release issuer is replaced by a small, explicit database fixture.
use super::*;
use crate::{
    model_builder::ModelBuilder,
    saved::SavedReply,
    web::{settings::Settings, DisplayTarget},
    workspace::Workspace,
};
use rusqlite::Connection;
use serde_json::json;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};
use typeql_protocol::{read_manifest::VERSION, refresh::AccessScope};

mod reader_generation;

const EVENTS: &str = r#"
local shop=tq.namespace("shop")
local dwh=tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)
shop.Event=tq.dimension{key=tq.Integer}
local Event=shop.Event
Event.identifier=Event.id.key[1]
Event:declare("version",tq.Integer)
Event:declare("buyer",tq.Integer)
Event:declare("amount",tq.Number)
local events=Event:materialized_as{
    database="dwh",table="EVENTS",max_lag=tq.minutes(20),
    refresh={mode="full"}}
events.ID=Event.id.key[1]
events.VERSION=Event.version
events.BUYER=Event.buyer
events.AMOUNT=Event.amount
dwh.EVENTS=events
Event.net=Event.amount + 2
local Buyers=Event.buyer:image{"buyer_id"}
Buyers.total=Event.net:sum{by=Event.buyer}
shop.Buyers=Buyers
"#;
const TOTALS: &str = r#"
local totals=Buyers:materialized_as{
    database="dwh",table="TOTALS",max_lag=tq.minutes(1),refresh={mode="full"}}
totals.ID=Buyers.buyer_id
totals.TOTAL=Buyers.total
dwh.TOTALS=totals
"#;
const FIRST: &str = "11111111111111111111111111111111";
const SECOND: &str = "22222222222222222222222222222222";

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("typeql-reader-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Branch {
    model: Arc<ModelBuilder>,
    dir: Directory,
}
impl Branch {
    fn new(source: &str) -> Self {
        let dir = Directory::new();
        let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        fs::write(
            dir.0.join("typeql.json"),
            json!({"library":sdk}).to_string(),
        )
        .unwrap();
        fs::write(
            dir.0.join("model.lua"),
            format!("{source}\nreturn Buyers\n"),
        )
        .unwrap();
        let model =
            ModelBuilder::owned_with_watcher(Workspace::load(&dir.0).unwrap(), false).unwrap();
        model.register_owner();
        let errors = model.rebuild_errors(|| false).unwrap();
        assert_eq!(errors, json!([]));
        Self { model, dir }
    }
    fn display(&self, max_lag: Option<u64>) -> DisplayRequest {
        DisplayRequest {
            selector: DisplayTarget::File {
                path: crate::platform::normalized(&self.dir.0.join("model.lua")),
            },
            scope: None,
            max_lag,
        }
    }
    fn manifest(&self, release: &str) -> ReadManifest {
        let profile = SchemaProfile::Sqlite;
        let SavedReply::ReadBindings { mut bindings, .. } = self
            .model
            .execute_saved(SavedRequest::ReadBindings { profile }, || false)
            .unwrap()
        else {
            panic!("no bindings")
        };
        for b in bindings.iter_mut().filter(|b| b.managed) {
            b.physical.database = format!("tq_release_{release}");
        }
        ReadManifest {
            version: VERSION,
            sdk: typeql_core::ENGINE_HASH.into(),
            scope: scope(),
            profile,
            release: release.into(),
            commit: format!("main-{release}"),
            bindings,
        }
    }
    fn compile(&self, manifest: &ReadManifest, max_lag: Option<u64>) -> Result<Value, String> {
        self.model
            .execute_saved(
                SavedRequest::CompileRelease {
                    request: Box::new(self.display(max_lag)),
                    manifest: Box::new(manifest.clone()),
                    predecessors: Vec::new(),
                    database: String::new(),
                },
                || false,
            )?
            .wire()
    }
}
fn scope() -> AccessScope {
    AccessScope {
        connection: "test".into(),
        role: "reader".into(),
        policy: "all".into(),
    }
}

#[test]
fn release_attests_only_the_exact_reader_at_a_managed_address() {
    let source = format!(
        r#"{EVENTS}{TOTALS}
shop.Row = tq.dimension{{key=tq.Integer}}
local Row = shop.Row
Row:declare("score",tq.Number)
local t = Row:materialized_as{{database="dwh",table="TOTALS",max_lag=tq.minutes(1)}}
t.ID=Row.id.key[1]
t.TOTAL=Row.score
dwh.ALIAS=t
local Buyers = Row
"#
    );
    let branch = Branch::new(&source);
    let manifest = branch.manifest(FIRST);
    assert!(branch.compile(&manifest, Some(60)).unwrap()["sql"]
        .as_str()
        .unwrap()
        .contains("TOTALS"));
    let revised = Branch::new(&source.replace("tq.Number)", "tq.NonZeroNumber)"));
    assert!(revised.compile(&manifest, None).is_err());
    assert!(branch.compile(&manifest, Some(59)).is_err());
    let mut unsealed = manifest.clone();
    for b in &mut unsealed.bindings {
        b.readers.clear();
    }
    assert!(branch.compile(&unsealed, None).is_err());
}

#[test]
fn filters_aliases_and_future_tables_before_search_including_the_release_lag() {
    let source = format!("{EVENTS}{TOTALS}");
    let branch = Branch::new(&source);
    let mut manifest = branch.manifest(FIRST);
    let quick = branch.compile(&manifest, Some(60)).unwrap();
    assert!(quick["sql"].as_str().unwrap().contains("TOTALS"), "{quick}");
    manifest
        .bindings
        .iter_mut()
        .find(|b| b.name == "dwh.TOTALS")
        .unwrap()
        .max_lag = None;
    let error = branch.compile(&manifest, Some(60)).unwrap_err();
    assert!(error.contains("deployed max_lag"), "{error}");
    manifest = branch.manifest(FIRST);

    let future = Branch::new(&source.replace("TOTALS", "FUTURE"));
    let issue = future.compile(&manifest, Some(60)).unwrap_err();
    assert!(
        issue.contains("FUTURE") && issue.contains("absent"),
        "{issue}"
    );
    let alternative = future.compile(&manifest, None).unwrap();
    let sql = alternative["sql"].as_str().unwrap();
    assert!(sql.contains("EVENTS") && !sql.contains("FUTURE"), "{sql}");

    let alias = Branch::new(
        &source
            .replace("totals.TOTAL=Buyers.total", "totals.TOTAL=Buyers.total + 1")
            .replace("TOTALS", "totals")
            .replace(",refresh={mode=\"full\"}", ""),
    );
    let issue = alias.compile(&manifest, Some(60)).unwrap_err();
    for token in ["totals", "local ", "deployed ", "main-", "equation"] {
        assert!(issue.contains(token), "{issue}");
    }
    let private = Branch::new(&format!(
        "{source}\nBuyers.mine=Buyers.total + 4\nshop.Unrelated=tq.dimension{{key=tq.Integer}}"
    ));
    let personal = private.compile(&manifest, Some(60)).unwrap();
    assert!(personal["sql"].as_str().unwrap().contains("mine"));
    let raw = Branch::new(EVENTS);
    let sql = raw.compile(&manifest, None).unwrap();
    assert!(!sql["sql"].as_str().unwrap().contains("TOTALS"));
    let mut wrong = manifest.clone();
    wrong.sdk.push('!');
    assert!(branch
        .compile(&wrong, None)
        .unwrap_err()
        .contains("update the SDK"));
    manifest.version += 1;
    assert!(branch
        .compile(&manifest, None)
        .unwrap_err()
        .contains("protocol"));
}

fn install(root: &Path, db: &Connection, manifest: &ReadManifest, amount: i64) {
    let physical =
        Connection::open(root.join(format!("tq_release_{}.sqlite", manifest.release))).unwrap();
    physical
        .execute_batch(&format!(
            "
        CREATE TABLE _tq_server_generation(singleton INTEGER,installation TEXT,release TEXT);
        CREATE TABLE EVENTS(ID INTEGER, BUYER INTEGER, AMOUNT REAL);
        INSERT INTO EVENTS VALUES(3, 5, {amount});
        CREATE TABLE TOTALS(ID INTEGER, TOTAL REAL);
        INSERT INTO TOTALS VALUES(5, {});",
            amount + 2
        ))
        .unwrap();
    physical
        .execute(
            "INSERT INTO _tq_server_generation VALUES (1,'test',?1)",
            [&manifest.release],
        )
        .unwrap();
    publish(db, manifest);
}

fn publish(db: &Connection, manifest: &ReadManifest) {
    db.execute(
        "INSERT INTO tq_server_releases VALUES(?1,?2,?3,'sqlite')",
        [
            &manifest.release,
            &serde_json::to_string(manifest).unwrap(),
            &serde_json::to_string(&manifest.scope).unwrap(),
        ],
    )
    .unwrap();
}

struct NoNetwork;
impl QueryBackend for NoNetwork {
    fn databases(&self) -> ApiResult<Value> {
        panic!("unexpected network")
    }
    fn execute<'a>(
        &'a self,
        _: String,
        _: Value,
        _: Value,
        _: usize,
        _: CancellationToken,
    ) -> crate::web::BackendFuture<'a> {
        panic!("unexpected network")
    }
}

fn journal(root: &Path) -> (PathBuf, Connection) {
    let path = root.join("state.sqlite");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE tq_server_state(singleton INTEGER,installation TEXT);
        INSERT INTO tq_server_state VALUES(1,'test');
        CREATE TABLE tq_server_releases(release TEXT,manifest TEXT,scope TEXT,profile TEXT);
        CREATE TABLE tq_server_active(singleton INTEGER PRIMARY KEY,release TEXT);
        CREATE TABLE tq_server_generation(singleton INTEGER PRIMARY KEY,release TEXT);",
    )
    .unwrap();
    (path, db)
}

fn activate(db: &Connection, release: &str, generation: &str) {
    let tx = db.unchecked_transaction().unwrap();
    tx.execute(
        "INSERT OR REPLACE INTO tq_server_active VALUES(1,?1)",
        [release],
    )
    .unwrap();
    tx.execute(
        "INSERT OR REPLACE INTO tq_server_generation VALUES(1,?1)",
        [generation],
    )
    .unwrap();
    tx.commit().unwrap();
}

#[tokio::test]
async fn two_branches_execute_against_one_release_even_during_a_switch() {
    let source = format!("{EVENTS}{TOTALS}");
    let current = Branch::new(&source);
    let old = Branch::new(&source.replace("amount + 2", "amount + 1"));
    let directory = Directory::new();
    let (path, db) = journal(&directory.0);
    install(&directory.0, &db, &current.manifest(FIRST), 17);
    install(&directory.0, &db, &current.manifest(SECOND), 41);
    assert!(sqlite::pin(&path, &scope(), None).is_err());
    activate(&db, FIRST, FIRST);
    assert!(sqlite::pin(
        &path,
        &AccessScope {
            role: "other".into(),
            ..scope()
        },
        None
    )
    .is_err());
    let app = |branch: &Branch| {
        let settings = Settings::with_environment(
            &branch.dir.0,
            HashMap::from([
                (
                    "TYPEQL_READ_SCOPE".into(),
                    serde_json::to_string(&scope()).unwrap(),
                ),
                ("TYPEQL_READ_SQLITE".into(), path.display().to_string()),
            ]),
        )
        .unwrap();
        App::new(settings, Arc::new(NoNetwork), 4310, "1".repeat(64)).unwrap()
    };
    let run = |pin: Pin, preview: Value| {
        pin.execute(
            Arc::new(NoNetwork),
            "sqlite".into(),
            preview,
            json!({}),
            10,
            CancellationToken::new(),
        )
    };
    let old_app = app(&old);
    let current_app = app(&current);
    let (a, pin_a) = old_app
        .compile_release(old.display(None), CancellationToken::new(), Arc::new(NoNetwork))
        .await
        .unwrap();
    let (b, pin_b) = current_app
        .compile_release(current.display(Some(60)), CancellationToken::new(), Arc::new(NoNetwork))
        .await
        .unwrap();
    let sql = a["sql"].as_str().unwrap();
    assert!(
        sql.contains("EVENTS") && !sql.contains("\"TOTAL\""),
        "{sql}"
    );
    activate(&db, SECOND, SECOND);
    let old_result = run(pin_a.unwrap(), a).await.unwrap();
    let new_result = run(pin_b.unwrap(), b).await.unwrap();
    let (c, pin_c) = old_app
        .compile_release(old.display(None), CancellationToken::new(), Arc::new(NoNetwork))
        .await
        .unwrap();
    let next = run(pin_c.unwrap(), c).await.unwrap();
    for (out, expected, generation) in [
        (old_result, 18., FIRST),
        (new_result, 19., FIRST),
        (next, 42., SECOND),
    ] {
        let sql = out["executedSql"].as_str().unwrap();
        assert!(sql.contains(generation), "{out}");
        assert_eq!(out["release"], generation);
        let total = out["columns"]
            .as_array()
            .unwrap()
            .iter()
            .position(|c| c["name"] == "total")
            .unwrap();
        assert_eq!(out["rows"][0][total].as_f64(), Some(expected), "{out}");
    }
    // A report-only release can keep the same physical address. Even a
    // genuine file from this installation cannot replace one binding.
    let mut report = current.manifest(SECOND);
    report.release = "33333333333333333333333333333333".into();
    publish(&db, &report);
    activate(&db, &report.release, SECOND);
    assert!(sqlite::pin(&path, &scope(), None).is_ok());
    report.bindings[0].physical.database = format!("tq_release_{FIRST}");
    db.execute(
        "UPDATE tq_server_releases SET manifest=?1 WHERE release=?2",
        [&serde_json::to_string(&report).unwrap(), &report.release],
    )
    .unwrap();
    let failure = sqlite::pin(&path, &scope(), None).err().unwrap();
    assert!(failure.message.contains("writer generation"), "{failure}");
    activate(&db, SECOND, SECOND);
    fs::copy(
        directory.0.join(format!("tq_release_{FIRST}.sqlite")),
        directory.0.join(format!("tq_release_{SECOND}.sqlite")),
    )
    .unwrap();
    let failure = sqlite::pin(&path, &scope(), None).err().unwrap();
    assert!(failure.message.contains("identity mismatch"), "{failure}");
}

#[tokio::test]
async fn only_execution_requires_a_release_and_an_explicit_external_input() {
    let source = EVENTS
        .replace("database=\"dwh\"", "database=\"raw\"")
        .replace("refresh={mode=\"full\"}", "");
    let branch = Branch::new(&source);
    let directory = Directory::new();
    let (path, db) = journal(&directory.0);
    let raw = directory.0.join("raw.sqlite");
    Connection::open(&raw)
        .unwrap()
        .execute_batch(
            "CREATE TABLE EVENTS(ID INTEGER, BUYER INTEGER, AMOUNT REAL);
        INSERT INTO EVENTS VALUES(9007199254740993, 5, 12);",
        )
        .unwrap();
    let settings = Settings::with_environment(
        &branch.dir.0,
        HashMap::from([
            (
                "TYPEQL_READ_SCOPE".into(),
                serde_json::to_string(&scope()).unwrap(),
            ),
            ("TYPEQL_READ_SQLITE".into(), path.display().to_string()),
            ("TYPEQL_READ_RAW_SQLITE".into(), raw.display().to_string()),
        ]),
    )
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/api", listener.local_addr().unwrap());
    let stop = CancellationToken::new();
    let token = "1".repeat(64);
    let server = tokio::spawn(crate::web::serve(
        listener,
        settings,
        Arc::new(NoNetwork),
        stop.clone(),
        token.clone(),
    ));
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let post = |path: &str, body: &Value| {
        client
            .post(format!("{url}/{path}"))
            .header("x-typeql-token", &token)
            .json(body)
            .send()
    };
    let mut request = json!({"selector":{"path":"model.lua"},"parameters":{}});
    let preview: Value = post("compile", &request)
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(preview["generation"].is_string(), "{preview}");
    request["generation"] = preview["generation"].clone();
    assert_eq!(post("execute", &request).await.unwrap().status(), 503);
    let manifest = branch.manifest(FIRST);
    assert!(manifest.bindings.iter().all(|b| !b.managed));
    install(&directory.0, &db, &manifest, 1000);
    activate(&db, FIRST, FIRST);
    let physical = directory.0.join(format!("tq_release_{FIRST}.sqlite"));
    assert!(sqlite::pin(&path, &scope(), Some(&physical)).is_err());
    assert!(sqlite::pin(&path, &scope(), Some(&path)).is_err());
    let result: Value = post("execute", &request)
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(result["release"], FIRST, "{result}");
    assert!(
        result["rows"][0]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_f64() == Some(14.)),
        "{result}"
    );
    // The short metric route resolves a name from this catalog and sends the
    // exact declaration to both endpoints. Exercise real base and computed
    // columns, including a key that cannot be represented by a JS number.
    let entries: Vec<Value> = client.get(format!("{url}/explorer/catalog"))
        .header("x-typeql-token", &token)
        .send().await.unwrap().json().await.unwrap();
    for (name, value) in [("identifier", json!("9007199254740993")), ("amount", json!(12.0)), ("net", json!(14.0))] {
        let entry = entries.iter().find(|e| e["saved"]["name"] == name).unwrap();
        assert_eq!(entry["receiver"], "shop.Event", "{entry}");
        let mut query = json!({"selector":{"saved":entry["saved"]},"parameters":{}});
        let preview: Value = post("compile", &query).await.unwrap().json().await.unwrap();
        assert!(preview["generation"].is_string(), "{preview}");
        query["generation"] = preview["generation"].clone();
        let data: Value = post("execute", &query).await.unwrap().json().await.unwrap();
        assert_eq!(data["release"], FIRST, "{data}");
        assert_eq!(data["rows"], json!([[value]]), "{data}");
    }
    stop.cancel();
    server.await.unwrap().unwrap();
}

#[test]
fn an_unread_column_does_not_invalidate_the_other_equations() {
    let source = format!("{EVENTS}{TOTALS}");
    let branch = Branch::new(&source);
    let mut manifest = branch.manifest(FIRST);
    let totals = manifest
        .bindings
        .iter_mut()
        .find(|b| b.name == "dwh.TOTALS")
        .unwrap();
    totals.equations.insert("EXTRA".into(), "new".into());
    let local = Branch::new(&source.replace(
        "dwh.TOTALS=totals",
        "totals.EXTRA=Buyers.total + 1\ndwh.TOTALS=totals",
    ));
    let preview = local.compile(&manifest, Some(60)).unwrap();
    let sql = preview["sql"].as_str().unwrap();
    assert!(sql.contains("TOTALS") && !sql.contains("EXTRA"), "{sql}");

    // Same population, but this time the incompatible column stores the
    // requested measure. Neither the field nor its aggregate shortcut may
    // be used. The base-table alternative is too old for the tighter limit.
    let updated =
        Branch::new(&source.replace("totals.TOTAL=Buyers.total", "totals.TOTAL=Buyers.total + 1"));
    let changed = updated.manifest(SECOND);
    let fallback = branch.compile(&changed, None).unwrap();
    let sql = fallback["sql"].as_str().unwrap();
    assert!(
        sql.contains("EVENTS") && !sql.contains("\"TOTAL\""),
        "{sql}"
    );
    let issue = branch.compile(&changed, Some(60)).unwrap_err();
    assert!(issue.contains("equation"), "{issue}");
}

#[test]
fn a_snowflake_qualified_alias_cannot_change_the_population_or_scope() {
    let source = format!("{EVENTS}{TOTALS}");
    let branch = Branch::new(&source);
    let mut manifest = branch.manifest(FIRST);
    manifest.profile = SchemaProfile::Snowflake;
    let database = "DB";
    let check = |m: &ReadManifest| {
        m.validate(
            &scope(),
            SchemaProfile::Snowflake,
            typeql_core::ENGINE_HASH,
            database,
        )
    };
    check(&manifest).unwrap();
    let mut alias = manifest.bindings[0].clone();
    alias.address.database = format!("DB.{}", alias.address.database);
    alias.physical = alias.address.clone();
    alias.managed = false;
    manifest.bindings.push(alias);
    assert!(check(&manifest).is_err());
    manifest.bindings.pop();
    let registry = manifest.bindings[0].physical.batches();
    let mut reserved = manifest.bindings[1].clone();
    reserved.address = registry.clone();
    reserved.physical = registry;
    reserved.managed = false;
    manifest.bindings.push(reserved);
    assert!(check(&manifest).is_err());
    for service in ["TQ_SERVER_RELEASES", "_tq_server_generation"] {
        let binding = manifest.bindings.last_mut().unwrap();
        binding.address.table = service.into();
        binding.physical = binding.address.clone();
        assert!(check(&manifest).is_err());
    }
}

#[test]
fn the_batch_lookup_uses_the_same_address_as_the_history() {
    let source = r#"
local history = tq.namespace("history")
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.set_default_namespace(shop)
tq.use(shop)
local State = tq.history{id = tq.Integer, revision = tq.Integer}
local V1 = State(1)
V1:declare("name", tq.String)
history.User = tq.one_of{V1, State("deleted")}
local Buyers = history.User
local users = Buyers:materialized_as {
    database = "dwh", table = "USER_HISTORY",
    changes = {input = {database = "raw", table = "USERS"}},
}
users.id = Buyers.key.id.key[1]
users.revision = Buyers.revision
users.VERSION = Buyers.version
users.GENERATION = Buyers.batch.generation
users.BATCH_ID = Buyers.batch.batch_id
users.NAME = Buyers.name
dwh.USER_HISTORY = users
Buyers.changed = Buyers.batch.breaking
Buyers = Buyers:with_namespace(shop:only{"changed"})
"#;
    let branch = Branch::new(source);
    let manifest = branch.manifest(FIRST);
    let preview = branch.compile(&manifest, None).unwrap();
    let sql = preview["sql"].as_str().unwrap();
    for table in ["USER_HISTORY", "USER_HISTORY__typeql_batches"] {
        assert!(
            sql.contains(&format!("\"tq_release_{FIRST}\".\"{table}\"")),
            "{sql}"
        );
    }
    assert!(!sql.contains("\"dwh\"."), "{sql}");
}
