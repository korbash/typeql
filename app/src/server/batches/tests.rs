//! Exercise the real HTTP listener, saved compiler, SQLite registries and
//! checks. Only the installed-SDK resolver is replaced by the checkout.
use super::*;
use crate::{server, workspace::Workspace};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command, time::Duration};

const MODEL: &str = r#"
local history = tq.namespace("history")
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.set_default_namespace(shop)
tq.use(shop)
local family = tq.history{id=tq.Integer, revision=tq.Integer}
local V = family(1)
V:declare("name",tq.String)
history.User = tq.one_of{V, family("deleted")}
local U = history.User
local t = U:materialized_as {database="dwh", table="USER_HISTORY",
    changes = {input = {database = "raw", table = "USERS"}}}
t.id=U.key.id.key[1]
t.revision=U.revision
t.VERSION=U.version
t.GENERATION=U.batch.generation
t.BATCH_ID=U.batch.batch_id
t.NAME=U.name
dwh.USER_HISTORY=t
local other=tq.history{id=tq.Integer,revision=tq.Integer}
local W=other(1)
W:declare("label",tq.String)
history.Item=tq.one_of{W,other("deleted")}
local I=history.Item
local item=I:materialized_as {database="dwh",table="ITEM_HISTORY",
    changes={input={database="raw",table="ITEMS"}}}
item.id=I.key.id.key[1]
item.revision=I.revision
item.VERSION=I.version
item.GENERATION=I.batch.generation
item.BATCH_ID=I.batch.batch_id
item.LABEL=I.label
dwh.ITEM_HISTORY=item
"#;

#[test]
fn http_publication() {
    // Isolate loader credentials and raw paths from all other tests.
    let key = "TYPEQL_BATCH_HTTP_TEST_DIR";
    let Some(root) = std::env::var_os(key) else {
        let path = std::env::temp_dir().join(format!("typeql-loader-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        let result = Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg(format!(
                "{}::http_publication",
                module_path!().split_once("::").unwrap().1
            ))
            .arg("--nocapture")
            .env(key, &path)
            .env("TQ_TEST_USERS", "x".repeat(32))
            .env("TYPEQL_REFRESH_RAW", path.join("raw.sqlite"))
            .env_remove("TYPEQL_REFRESH_SCOPE")
            .env_remove("TYPEQL_REFRESH_BATCHES")
            .env_remove("TYPEQL_REFRESH_FAIL")
            .env_remove("TYPEQL_REFRESH_PAUSED_AT")
            .env("TYPEQL_REFRESH_DELIVERY", "coordinated")
            .status()
            .unwrap();
        assert!(
            result.success(),
            "HTTP publication fixture retained in {}",
            path.display()
        );
        // A misspelt --exact filter also exits successfully. Check the
        // persisted outcome from the parent process before cleaning up.
        let raw = Connection::open_with_flags(
            path.join("raw.sqlite"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        assert_eq!(
            raw.query_row("SELECT count(*) FROM _tq_published", [], |row| row
                .get::<_, usize>(0))
                .unwrap(),
            6
        );
        drop(raw);
        fs::remove_dir_all(path).unwrap();
        return;
    };
    let root = Path::new(&root);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let config: Config = serde_json::from_value(json!({
        "project":"store", "profile":"sqlite",
        "scope":{"connection":"sqlite","role":"writer","policy":"all"},
        "read_scope":{"connection":"sqlite","role":"reader","policy":"all"},
        "repository":root.join("main.json"),"journal":root.join("typeql-server.sqlite"),
        "adapter":std::env::current_exe().unwrap(), "listen":addr,
        "loaders":[{"token_env":"TQ_TEST_USERS","sources":["raw.USERS","raw.ITEMS"]}]
    }))
    .unwrap();
    let export = root.join("export");
    fs::create_dir(&export).unwrap();
    fs::write(
        export.join("typeql.json"),
        json!({"library":Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()}).to_string(),
    )
    .unwrap();
    fs::write(export.join("model.lua"), MODEL).unwrap();
    let model = ModelBuilder::owned(Workspace::load(&export).unwrap()).unwrap();
    let build = Build {
        commit: "main1".into(),
        sdk: "checkout".into(),
        tree: "export".into(),
        build_id: release::request(&config, &model, None).unwrap().build,
    };
    fs::write(&config.repository, serde_json::to_string(&build).unwrap()).unwrap();
    Journal::initialize(&config).unwrap();
    let journal = server::start(&config).unwrap();
    let db = Connection::open(root.join("raw.sqlite")).unwrap();
    db.execute_batch(r#"
        CREATE TABLE BATCHES(source TEXT,batch_id INTEGER,breaking INTEGER,published_at TEXT,rows INTEGER,PRIMARY KEY(source,batch_id));
        CREATE TABLE USERS(_batch_id INTEGER NOT NULL, id INTEGER NOT NULL, revision INTEGER NOT NULL, version INTEGER NOT NULL, params JSON);
        CREATE TABLE ITEMS(_batch_id INTEGER NOT NULL, id INTEGER NOT NULL, revision INTEGER NOT NULL, version INTEGER NOT NULL, params JSON);
        INSERT INTO ITEMS VALUES(1,10,5,1,'{"label":"book"}');
        INSERT INTO USERS VALUES(1,10,5,1,'{"name":"Alice"}'),(2,10,9,1,'{"name":"Bob"}'),(3,10,9,1,'{"name":"conflict"}');
    "#).unwrap();
    // Hold the real publisher inside the journal transaction, before the
    // raw transaction, until the HTTP client has submitted the next batch.
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Mutex,
    };
    let hold = Arc::new(AtomicBool::new(false));
    let (started, checking) = mpsc::channel();
    let (resume, released) = mpsc::channel();
    let producer = Publisher {
        families: Default::default(),
        config: config.clone(),
        resolve: Box::new({
            let model = model.clone();
            let expected = build.clone();
            let hold = hold.clone();
            let released = Mutex::new(released);
            move |_config, actual| {
                if actual != &expected {
                    return Err("different build".into());
                }
                if hold.swap(false, Ordering::SeqCst) {
                    started.send(()).unwrap();
                    released
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(30))
                        .unwrap();
                }
                Ok(model.clone())
            }
        }),
    };
    drop(listener);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let server = rt.spawn(server::serve(config.clone(), producer));
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap();
    for _ in 0..200 {
        if client
            .get(format!("http://{addr}/readyz"))
            .send()
            .is_ok_and(|r| r.status().is_success())
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let endpoint = format!("http://{addr}/api/v1/batches/publish");
    let send = |body: &Value, code: u16| {
        let response = client
            .post(&endpoint)
            .bearer_auth("x".repeat(32))
            .json(body)
            .send()
            .unwrap();
        let status = response.status();
        if code == 503 {
            assert_eq!(response.headers()["retry-after"], "5");
        }
        let result = response.json::<Value>().unwrap();
        assert_eq!(status, code, "{body} returned {result}");
        result
    };
    let mut request =
        json!({"source":"raw.USERS","generation":"initial","batch_id":1,"rows":1});
    let mut wrong = request.clone();
    wrong["source"] = json!("raw.DEALS");
    send(&wrong, 403);
    wrong["sql"] = json!("invalid");
    send(&wrong, 400);
    wrong = request.clone();
    wrong["rows"] = json!(0);
    let mut next = request.clone();
    next["batch_id"] = json!(2);
    let gap = send(&next, 409);
    assert_eq!(gap["reason"], "predecessor_not_accepted");
    assert_eq!(gap["predecessor_batch_id"], 1);
    assert_eq!(gap["examined"], false);
    assert_eq!(send(&wrong, 422)["reason"], "rejected");
    assert_eq!(send(&next, 409), gap);
    assert_eq!(
        db.query_row("SELECT count(*) FROM BATCHES", [], |r| r.get::<_, usize>(0))
            .unwrap(),
        0
    );
    // Race the first two submissions, then lose and replay the response.
    let saved = std::thread::scope(|s| {
        let a = s.spawn(|| send(&request, 200));
        let b = s.spawn(|| send(&request, 200));
        let a = a.join().unwrap();
        assert_eq!(a, b.join().unwrap());
        a
    });
    assert_eq!(saved["rows"], 1);
    let first = request.clone();
    server::deploy::with_paused_publication(&journal, || {
        assert_eq!(send(&first, 200), saved);
        send(&next, 503);
        assert_eq!(
            db.query_row("SELECT count(*) FROM BATCHES", [], |r| r.get::<_, usize>(0))
                .unwrap(),
            1
        );
    });
    let mut invalid = first.clone();
    invalid["unexpected"] = json!(true);
    send(&invalid, 400);
    request["batch_id"] = json!(2);
    send(&request, 409);
    journal
        .switch(None, &build, |tx| {
            release::open_fixture(tx, &build, &config)
        })
        .unwrap();
    request["batch_id"] = json!(3);
    send(&request, 409);
    let enqueue = |batch: &Value| {
        let response = client
            .post(&endpoint)
            .bearer_auth("x".repeat(32))
            .header("Prefer", "respond-async")
            .json(batch)
            .send()
            .unwrap();
        assert_eq!(response.status(), 202);
        let location = response.headers()["location"].to_str().unwrap().to_string();
        let body = response.json::<Value>().unwrap();
        assert_eq!(
            location,
            format!(
                "/api/v1/operations/{}",
                body["operation_id"].as_str().unwrap()
            )
        );
        location
    };
    let poll = |location: &str, wait: u64, expected: u16| {
        let response = client
            .get(format!("http://{addr}{location}?wait={wait}"))
            .bearer_auth("x".repeat(32))
            .send()
            .unwrap();
        assert_eq!(response.status(), expected);
        if expected == 202 {
            assert_eq!(response.headers()["location"], location);
        }
        let body = response.json::<Value>().unwrap();
        if expected == 202 {
            assert!(location.ends_with(body["operation_id"].as_str().unwrap()));
        }
        body
    };
    request["batch_id"] = json!(2);
    hold.store(true, Ordering::SeqCst);
    let second = server::deploy::with_paused_publication(&journal, || {
        let location = enqueue(&request);
        poll(&location, 1, 202);
        assert!(checking.try_recv().is_err());
        assert_eq!(enqueue(&request), location);
        location
    });
    checking.recv_timeout(Duration::from_secs(15)).unwrap();
    // Readiness and acceptance remain live under the journal reservation.
    server::reconcile(&config, &journal).unwrap();
    // A different family finishes while the first is still checking.
    let mut other = first.clone();
    other["source"] = json!("raw.ITEMS");
    assert_eq!(send(&other, 200)["rows"], 1);
    assert_eq!(enqueue(&request), second);
    send(&request, 503);
    assert_eq!(poll(&second, 0, 202)["status"], "checking");
    request["batch_id"] = json!(3);
    let gap = send(&request, 409);
    assert_eq!(gap["predecessor_batch_id"], 2);
    let response = client
        .post(&endpoint)
        .bearer_auth("x".repeat(32))
        .header("Prefer", "respond-async")
        .json(&request)
        .send()
        .unwrap();
    assert_eq!(response.status(), 409);
    assert_eq!(response.json::<Value>().unwrap(), gap);
    let published = std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(100));
            resume.send(()).unwrap();
        });
        poll(&second, 20, 200)
    });
    assert_eq!(send(&next, 200), published);
    let third = enqueue(&request);
    let conflict = poll(&third, 20, 422);
    let mut fourth = request.clone();
    fourth["batch_id"] = json!(4);
    assert_eq!(send(&fourth, 409)["predecessor_batch_id"], 3);
    assert_eq!(send(&request, 422), conflict);
    assert_eq!(poll(&second, 0, 200), published);
    assert_eq!(conflict["violations"][0]["id"], json!([10]));
    assert_eq!(conflict["violations"][0]["revision"], 9);
    let error = conflict["violations"][0]["error"].as_str().unwrap();
    for witness in [
        "raw.USERS",
        "old_batch=2",
        "old_version=1",
        "new_batch=3",
        "new_version=1",
    ] {
        assert!(error.contains(witness), "{error}");
    }
    db.execute_batch(
        "UPDATE USERS SET revision=2 WHERE _batch_id=3;
      INSERT INTO USERS VALUES(3,10,10,-1,NULL);",
    )
    .unwrap();
    send(&request, 422);
    request["rows"] = json!(2);
    send(&request, 200);
    request["breaking"] = json!(true);
    send(&request, 409);
    assert_eq!(send(&first, 200), saved);
    assert_eq!(poll(&third, 0, 422), conflict);
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM BATCHES WHERE source='raw.USERS'",
            [],
            |row| row.get::<_, usize>(0)
        )
        .unwrap(),
        3
    );
    // Equal and conflicting repeats against accepted history both fail.
    db.execute_batch(r#"INSERT INTO USERS VALUES(4,10,10,1,'{"name":"resurrection"}')"#)
        .unwrap();
    request["breaking"] = json!(false);
    request["batch_id"] = json!(4);
    request["rows"] = json!(1);
    send(&request, 422);
    db.execute_batch(
        r#"UPDATE USERS SET params='{"name":"Bob"}',revision=9 WHERE _batch_id=4"#,
    )
        .unwrap();
    let repeat = send(&request, 422);
    assert_eq!(repeat["violations"][0]["revision"], 9);
    db.execute_batch("UPDATE USERS SET revision=11 WHERE _batch_id=4")
        .unwrap();
    send(&request, 200);
    assert_eq!(
        Connection::open(journal.path().unwrap())
            .unwrap()
            .query_row(
                "SELECT batch_id FROM USER_HISTORY WHERE id=10 AND revision=9",
                [],
                |row| row.get::<_, u64>(0)
            )
            .unwrap(),
        2
    );

    request["batch_id"] = json!(5);
    request["rows"] = json!(2);
    // The error names the row and the first path that does not fit.
    db.execute_batch(
        r#"INSERT INTO USERS VALUES(5,10,12,-1,NULL),(5,10,13,1,'{"name":7}')"#,
    )
    .unwrap();
    let misfit = send(&request, 422);
    let violation = &misfit["violations"][0];
    assert_eq!(violation["id"], json!([10]));
    assert_eq!(violation["revision"], 13);
    assert_eq!(violation["version"], 1);
    assert_eq!(violation["path"], "name");
    db.execute_batch(
        "UPDATE USERS SET version=-1,revision=12,params=NULL WHERE revision=13",
    )
        .unwrap();
    send(&request, 422);
    db.execute_batch("DELETE FROM USERS WHERE rowid=(SELECT max(rowid) FROM USERS)")
        .unwrap();
    request["rows"] = json!(1);
    send(&request, 200);
    server.abort();
    drop(rt);
    model.shutdown();
}

#[test]
fn legacy_handover_covers_only_the_accepted_prefix_of_this_input() {
    let address = Address {
        database: "raw".into(),
        table: "USERS".into(),
    };
    let raw = Position {
        address: address.clone(),
        generation: fingerprint(&address),
        version: 42,
    };
    for (profile, generation) in [
        (SchemaProfile::Sqlite, "initial"),
        (SchemaProfile::Snowflake, raw.generation.as_str()),
    ] {
        let covers = |positions: &[Position], source, generation: &str, batch| {
            archived(profile, &address, positions, source, generation, batch)
        };
        let prefix = std::slice::from_ref(&raw);
        assert!(covers(prefix, "raw.USERS", generation, 42));
        assert!(covers(prefix, "raw.USERS", generation, 40));
        assert!(!covers(prefix, "raw.USERS", generation, 43));
        assert!(!covers(prefix, "raw.USERS", "other", 42));
        assert!(!covers(prefix, "raw.DEALS", generation, 42));
        assert!(!covers(&[], "raw.USERS", generation, 42));
        let mut foreign = raw.clone();
        foreign.generation = "different".into();
        assert!(!covers(&[foreign], "raw.USERS", generation, 42));
    }
}
