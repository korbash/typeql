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
t.id=U.id
t.revision=U.revision
t.VERSION=U.version
t.GENERATION=U.batch.generation
t.BATCH_ID=U.batch.id
t.NAME=U.name
dwh.USER_HISTORY=t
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
            .env("TYPEQL_REFRESH_MAX_BATCHES", "1")
            .env_remove("TYPEQL_REFRESH_FAIL")
            .env_remove("TYPEQL_REFRESH_PAUSED_AT")
            .env_remove("TYPEQL_REFRESH_SCHEMA_APPROVALS")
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
            5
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
        "loaders":[{"token_env":"TQ_TEST_USERS","sources":["raw.USERS"]}]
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
        CREATE TABLE BATCHES(source,batch_id,version,schema_version,kind,breaking,
                             published_at,parts,rows,content_hash,PRIMARY KEY(source,batch_id,version));
        CREATE TABLE SCHEMAS(source,schema_version,version,input_table,layout,columns);
        CREATE TABLE GONE(_batch_id INTEGER NOT NULL, revision INTEGER NOT NULL, id INTEGER NOT NULL);
        CREATE TABLE LIVE(NAME TEXT NOT NULL, _batch_id INTEGER NOT NULL, revision INTEGER NOT NULL, id INTEGER NOT NULL);
        INSERT INTO SCHEMAS VALUES('raw.USERS',10,0,'GONE',
          '{"_batch_id":{"type":"INTEGER","nullable":false},"revision":{"type":"INTEGER","nullable":false},"id":{"type":"INTEGER","nullable":false}}',
          '{"id":"id"}');
        INSERT INTO SCHEMAS SELECT source,11,1,'LIVE',
          json_set(layout,'$.NAME',json('{"type":"TEXT","nullable":false}')),'{"id":"id","NAME":"NAME"}' FROM SCHEMAS;
        INSERT INTO LIVE VALUES('Alice',1,5,10),('Bob',2,9,10),('conflict',3,9,10);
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
        config: config.clone(),
        resolve: Box::new({
            let model = model.clone();
            let expected = build.clone();
            let hold = hold.clone();
            let released = Mutex::new(released);
            move |config, actual| {
                if actual != &expected {
                    return Err("different build".into());
                }
                // A second instance cannot switch contracts during compilation.
                let lock = Connection::open(&config.journal).unwrap();
                lock.busy_timeout(Duration::ZERO).unwrap();
                assert!(lock.execute_batch("BEGIN IMMEDIATE").is_err());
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
        let result = response.json::<Value>().unwrap();
        assert_eq!(status, code, "{body} returned {result}");
        result
    };
    let deleted = json!({"version":0,"schema_version":10,"expected_rows":0});
    let live = json!({"version":1,"schema_version":11,"expected_rows":1});
    let mut request = json!({"source":"raw.USERS","generation":"initial","batch_id":1,
        "kind":"snapshot","parts":[deleted,live]});
    let mut wrong = request.clone();
    wrong["source"] = json!("raw.DEALS");
    send(&wrong, 403);
    wrong["sql"] = json!("invalid");
    send(&wrong, 400);
    wrong = request.clone();
    wrong["parts"] = json!([live]);
    send(&wrong, 422);
    // Drop the reply immediately after commit. Concurrent retries return
    // exactly the same timestamp and hashes without a second publication.
    drop(
        client
            .post(&endpoint)
            .bearer_auth("x".repeat(32))
            .json(&request)
            .send()
            .unwrap(),
    );
    let saved = std::thread::scope(|s| {
        let a = s.spawn(|| send(&request, 200));
        let b = s.spawn(|| send(&request, 200));
        let a = a.join().unwrap();
        assert_eq!(a, b.join().unwrap());
        a
    });
    assert_eq!(saved["rows"], 1);
    assert_eq!(saved["parts"][0]["rows"], 0);
    assert_eq!(
        saved["parts"][0]["content_hash"],
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    let first = request.clone();
    request["kind"] = json!("delta");
    request["batch_id"] = json!(2);
    request["parts"] = json!([live]);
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
    let second = enqueue(&request);
    checking.recv_timeout(Duration::from_secs(15)).unwrap();
    // Readiness and acceptance remain live under the journal reservation.
    server::reconcile(&config, &journal).unwrap();
    assert_eq!(enqueue(&request), second);
    send(&request, 503);
    assert_eq!(poll(&second, 0, 202)["status"], "checking");
    request["batch_id"] = json!(3);
    let third = enqueue(&request);
    assert_ne!(third, second);
    assert_eq!(poll(&third, 1, 202)["status"], "queued");
    let published = std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(100));
            resume.send(()).unwrap();
        });
        poll(&second, 20, 200)
    });
    let conflict = poll(&third, 20, 422);
    assert_eq!(send(&request, 422), conflict);
    assert_eq!(poll(&second, 0, 200), published);
    assert_eq!(conflict["violations"][0]["id"], 10);
    assert_eq!(conflict["violations"][0]["revision"], 9);
    db.execute_batch(
        "UPDATE LIVE SET NAME='old',revision=2 WHERE _batch_id=3;
      INSERT INTO GONE VALUES(3,10,10);",
    )
    .unwrap();
    send(&request, 422);
    request["parts"] = json!([{"version":0,"schema_version":10,"expected_rows":1},live]);
    send(&request, 200);
    request["breaking"] = json!(true);
    send(&request, 409);
    assert_eq!(send(&first, 200), saved);
    assert_eq!(poll(&third, 0, 422), conflict);
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM BATCHES", [], |row| row
            .get::<_, usize>(0))
            .unwrap(),
        5
    );
    // The target is still empty. A live row conflicts with the earlier
    // unprocessed tombstone, and identical replay in a later delta does
    // not change the first batch of the original observation.
    db.execute_batch("INSERT INTO LIVE VALUES('resurrection',4,10,10)")
        .unwrap();
    request["breaking"] = json!(false);
    request["batch_id"] = json!(4);
    request["parts"] = json!([live]);
    send(&request, 422);
    db.execute_batch("UPDATE LIVE SET NAME='Bob',revision=9 WHERE _batch_id=4")
        .unwrap();
    send(&request, 200);
    assert_eq!(
        db.query_row(
            "SELECT batch_id FROM _tq_pairs WHERE id=10 AND revision=9",
            [],
            |row| row.get::<_, u64>(0)
        )
        .unwrap(),
        2
    );

    request["kind"] = json!("snapshot");
    request["batch_id"] = json!(5);
    request["parts"] = json!([deleted, live]);
    db.execute_batch("INSERT INTO LIVE VALUES('Bob',5,9,10)")
        .unwrap();
    send(&request, 422); // behind the latest Deleted
    db.execute_batch("DELETE FROM LIVE WHERE _batch_id=5")
        .unwrap();
    request["parts"][1]["expected_rows"] = json!(0);
    send(&request, 422); // missing a known key
    db.execute_batch("INSERT INTO GONE VALUES(5,10,10),(5,10,10)")
        .unwrap();
    request["parts"][0]["expected_rows"] = json!(2);
    send(&request, 422); // snapshot keys must be unique
    db.execute_batch("DELETE FROM GONE WHERE rowid=(SELECT max(rowid) FROM GONE)")
        .unwrap();
    request["parts"][0]["expected_rows"] = json!(1);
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
