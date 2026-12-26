//! Exercise the real two-process verification protocol. The test only
//! supplies the interval and the publications persisted by refresh_sqlite.
use super::{fixture::Case, Action};
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

#[test]
fn family_formats_follow_priority_on_every_delivery_and_reject_bad_envelopes() {
    let c = Case::new(
        r#"
local n = tq.namespace("profiles")
local db = tq.namespace("dwh")
tq.use(n)
tq.set_default_namespace(n)
local family = tq.family{name="profiles.User", key=tq.String, revision=tq.Integer,
    versions={-1,2,1,-2,-3,-4,0}}
local H = family.states
local v = H.version
H:declare("deleted", tq.True, {when=v:eq(-1)})
H:declare("name", tq.String, {when=v:gt(0)})
H:declare("country", tq.String, {when=v:eq(2)})
H:declare("raw_name", tq.Integer, {when=v:eq(-2), from="name"})
H:declare("raw_country", tq.String, {when=v:eq(-3), from="country"})
local t = H:materialized_as{database="dwh", table="PROFILES_HISTORY",
    changes={input={database="raw",table="PROFILES"}}}
t.id=H.key.id.key[1]
t.revision=H.revision
t.V=H.version
t.G=H.batch.generation
t.B=H.batch.batch_id
t.D=H.deleted
t.N=H.name
t.C=H.country
t.RN=H.raw_name
t.RC=H.raw_country
db.PROFILES_HISTORY=t
"#,
    );
    c.raw
        .execute_batch(
            "CREATE TABLE PROFILES(_batch_id INTEGER NOT NULL,
        id TEXT NOT NULL, revision INTEGER NOT NULL, params JSON NOT NULL)",
        )
        .unwrap();
    for (i, (revision, doc, expected, latest)) in [
        (8, r#"{"name":"Ada","country":"DE","version":77}"#, 2, 2),
        (9, r#"{"name":"Ada","country":7}"#, 1, 1),
        (7, r#"{"deleted":true,"name":"Ada","country":"UK"}"#, -1, 1),
        (10, r#"{"name":0,"country":"DE"}"#, -2, -2),
        (11, r#"{"deleted":true}"#, -1, -1),
        (6, r#"{"country":"CA"}"#, -3, -1),
        (12, r#"{"name":"","country":"FR","deleted":false}"#, 2, 2),
        (4, r#"{}"#, -4, 2),
    ]
    .into_iter()
    .enumerate()
    {
        let batch = i as u64 + 1;
        c.raw
            .execute(
                "INSERT INTO PROFILES VALUES(?,'42',?,?)",
                rusqlite::params![batch, revision, doc],
            )
            .unwrap();
        c.publish("PROFILES", batch, false);
        let value: i64 = c
            .dwh
            .query_row(
                "SELECT V FROM PROFILES_HISTORY WHERE revision=?",
                [revision],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(value, expected, "{doc}");
        let winner: i64 = c
            .dwh
            .query_row(
                "SELECT V FROM PROFILES_HISTORY ORDER BY revision DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(winner, latest);
    }
    let stale: i64 = c
        .dwh
        .query_row(
            "SELECT count(*) FROM PROFILES_HISTORY WHERE
           (V<>2 AND C IS NOT NULL) OR (V<=0 AND N IS NOT NULL)
           OR (V=-2 AND (RN IS NOT 0 OR RC IS NOT NULL))
           OR (V=-3 AND RC IS NOT 'CA') OR (V<>-1 AND D IS NOT NULL)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stale, 0);

    // Even a catch-all error version must not mask a malformed envelope.
    for bad in ["'[]'", "'{'", "'null'", "'42'"] {
        c.raw
            .execute_batch(&format!(
                "DELETE FROM PROFILES WHERE _batch_id=9;
             INSERT INTO PROFILES VALUES(9,'42',13,'{{}}'),(9,'43',14,{bad});"
            ))
            .unwrap();
        if bad == "'[]'" {
            c.draft("PROFILES", 9, false);
        }
        c.reject("PROFILES_HISTORY", None);
    }
    for row in [
        "(9,'42',13,'{}')",
        "(9,'42',9,'{}')",
        "(9,'44','oops','{}')",
    ] {
        c.raw
            .execute_batch(&format!(
                "DELETE FROM PROFILES WHERE _batch_id=9;
             INSERT INTO PROFILES VALUES(9,'42',13,'{{\"deleted\":true}}'),{row};"
            ))
            .unwrap();
        c.reject("PROFILES_HISTORY", None);
    }
    let total: i64 = c
        .dwh
        .query_row("SELECT count(*) FROM PROFILES_HISTORY", [], |r| r.get(0))
        .unwrap();
    assert_eq!(total, 8);
}

const MODEL: &str = r#"
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)
local history=tq.namespace("history")
local State=tq.history{id=tq.Integer,revision=tq.Integer}
local V=State(1)
history.User=tq.one_of{V, State("deleted")}
local H=history.User
local h=H:materialized_as{database="dwh",table="USERS_HISTORY",changes={input={database="raw",table="USERS"}}}
h.id=H.key.id.key[1]
h.revision=H.revision
h.VERSION=H.version
h.GENERATION=H.batch.generation
h.BATCH_ID=H.batch.batch_id
dwh.USERS_HISTORY=h

"#;

/// Exercise one changing family with increasingly wide saved catalogs.
/// TYPEQL_PROFILE_FAMILIES=1,6,246 enables the larger local measurements.
#[test]
fn current_increment_keeps_updates_deletes_and_a_new_key() {
    use std::time::Instant;
    let sizes = std::env::var("TYPEQL_PROFILE_FAMILIES").unwrap_or_else(|_| "1".into());
    for size in sizes.split(',').map(|s| s.parse::<usize>().unwrap()) {
        let family = |i| {
            format!(
                r#"
local db=tq.namespace("dwh")
local i={i}
    local n=tq.namespace("instruments_"..i)
    tq.set_default_namespace(n)
    tq.use(n)
    local f=tq.history{{id=tq.Integer,revision=tq.Integer}}
    local v=f(1)
    v:declare("level",tq.Integer)
    n.H=tq.one_of{{v,f("deleted")}}
    local H=n.H
    local table="GAUGE_"..i
    local h=H:materialized_as{{database="dwh",table=table.."_HISTORY",changes={{input={{database="raw",table=table}}}}}}
    h.id=H.key.id.key[1]
    h.revision=H.revision
    h.V=H.version
    h.G=H.batch.generation
    h.B=H.batch.batch_id
    h.LEVEL=H.level
    db[table.."_HISTORY"]=h
    n.Current=H:current()
    local C=n.Current
    local t=C:materialized_as{{database="dwh",table=table,refresh={{mode="incremental"}}}}
    t.ID=C.id.key[1]
    t.LEVEL=C.level
    db[table]=t
"#
            )
        };
        let case = Case::new(&family(1));
        let dir = Path::new(case.dwh.path().unwrap()).parent().unwrap();
        for i in 2..=size {
            fs::write(dir.join(format!("gauges_{i}.lua")), family(i)).unwrap();
        }
        case.family("GAUGE_1", &[("LEVEL", "INTEGER", "level")]);
        let preview = case.invoke_refresh("--preflight", &[], None);
        // The offline command has no adapter. Reject --run even if valid.
        assert!(!preview.status.success());
        let start = Instant::now();
        let out = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
            .current_dir(dir)
            .args(["refresh", "--preflight", "--scope", "scope.json"])
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_EXPLORER_AUTOSTART", "0")
            .env_remove("TYPEQL_ROOT")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let preflight: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            preflight["request"]["targets"].as_object().unwrap().len(),
            size * 2
        );
        eprintln!(
            "families={size} offline_ms={} checks={} jobs={} bytes={}",
            start.elapsed().as_millis(),
            preflight["checks"],
            preflight["jobs"],
            out.stdout.len()
        );
        case.raw
            .execute_batch(
                "WITH RECURSIVE seq(id) AS (SELECT 1 UNION ALL SELECT id+1 FROM seq WHERE id<64)
            INSERT INTO GAUGE_1_V1(_batch_id,id,LEVEL) SELECT 1,id,10*id FROM seq",
            )
            .unwrap();
        for batch in [1, 2] {
            if batch == 2 {
                case.raw
                    .execute_batch(
                        "INSERT INTO GAUGE_1_V1(_batch_id,id,LEVEL) VALUES(2,2,42),(2,65,650)",
                    )
                    .unwrap();
                case.delete("GAUGE_1", 2, 1);
            }
            case.draft("GAUGE_1", batch, false);
            for target in ["GAUGE_1_HISTORY", "GAUGE_1"] {
                let start = Instant::now();
                let run = case.run(target, &[]);
                let counters = &run.receipt.counters;
                eprintln!("families={size} batch={batch} target={target} action={:?} elapsed_ms={} jobs={} before={} after={} written={}",
                    run.plan.action,start.elapsed().as_millis(),run.receipt.results.len(),counters.rows_before,counters.rows_after,counters.written);
                assert_eq!(
                    run.position(if target == "GAUGE_1" {
                        "GAUGE_1_HISTORY"
                    } else {
                        "GAUGE_1"
                    }),
                    batch
                );
            }
        }
        let mut stmt = case
            .dwh
            .prepare("SELECT ID,LEVEL FROM GAUGE_1 ORDER BY ID")
            .unwrap();
        let actual = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            actual,
            (2..=65)
                .map(|id| (id, if id == 2 { 42 } else { id * 10 }))
                .collect::<Vec<_>>()
        );
    }
}

fn head(case: &Case) -> Value {
    // Verify does not advance _tq_publications. Its actual receipt and
    // the complete bound plan live in _tq_runs.
    let (plan, receipt): (String, String) = case
        .dwh
        .query_row(
            "SELECT r.plan, r.receipt FROM _tq_heads h JOIN _tq_runs r USING(plan_id)
         WHERE h.address='USERS_HISTORY'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    json!({
        "plan": serde_json::from_str::<Value>(&plan).unwrap(),
        "receipt": serde_json::from_str::<Value>(&receipt).unwrap()
    })
}

fn snapshot(case: &Case, file: &Path) {
    case.dwh
        .execute("VACUUM INTO ?", [file.to_str().unwrap()])
        .unwrap();
}

fn interval(before: &Value, entries: &[&Value]) -> Value {
    let after = &entries.last().unwrap()["receipt"];
    let before = &before["receipt"];
    json!({
        "scope": after["scope"],
        "from": before["plan_id"], "to": after["plan_id"],
        "inputs": {"dwh.USERS_HISTORY":{
            "previous":{"database":"prior", "table":"USERS_HISTORY"},
            "single_writer":true, "independent":true,
            "comparison":{"previous":"sqlite-integer-utc-v1", "current":"sqlite-integer-utc-v1", "exact":true},
            "publications":{
                "from":before["publication"], "to":after["publication"],
                "same_visibility":true, "entries":entries
            }
        }}
    })
}

fn cli(dir: &Path, head: &Value, args: &[&str]) -> Output {
    let slice = head["receipt"]["plan_id"].as_str().unwrap();
    Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
        .current_dir(dir)
        .args(args)
        .args(["--scope", "scope.json", "--slice", slice])
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .env("TYPEQL_EXPLORER_AUTOSTART", "0")
        .env("TYPEQL_EDITOR_BRIDGE", "0")
        .env_remove("TYPEQL_ROOT")
        .env("TYPEQL_DATA_TESTS_SQLITE_FIXTURE", "users")
        .output()
        .unwrap()
}

fn success(output: Output) -> Value {
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn check_count(report: &Value, rows: u64) {
    let acceptance = &report["acceptance"];
    assert!(acceptance["rejection"].is_null(), "{report}");
    assert_eq!(acceptance["jobs"], json!({}), "{report}");
    assert!(
        !report["scoped_jobs"].as_array().unwrap().is_empty(),
        "{report}"
    );
    let observations = acceptance["observations"].as_array().unwrap();
    assert!(
        observations
            .iter()
            .any(|o| o["key"]["table"] == "USERS_HISTORY"
                && o["origin"] == "exact_metadata"
                && o["value"] == rows
                && o["rejection"].is_null()),
        "{report}"
    );
}

#[test]
fn the_batch_wire_accepts_version_and_conditional_row_checks() {
    let model=MODEL.replace("history.User=", "V:declare(\"score\",tq.Integer)\nV:declare(\"level\",tq.Integer,{when=V.score:gte(2)})\nhistory.User=").replace("dwh.USERS_HISTORY=", "h.SCORE=H.score\nh.LEVEL=H.level\ndwh.USERS_HISTORY=");
    let case = Case::new(&model);
    let dir = Path::new(case.dwh.path().unwrap()).parent().unwrap();
    let slice = json!({"receipt": {"plan_id": "facts"}});
    let packet = success(cli(dir, &slice, &["data-tests", "--batch"]));
    let checks = packet["checks"].as_array().unwrap();
    for kind in ["fact_version", "when"] {
        let mut matches = checks.iter().filter(|check| check["kind"] == kind);
        let check = matches.next().unwrap();
        assert_eq!(check["unit"], "rows");
        assert_eq!(check["evidence"]["kind"], "sql");
        assert!(matches.next().is_none());
    }
}

#[test]
fn history_replays_sqlite_verify_and_ingest_once_for_report_and_cost() {
    let case = Case::new(MODEL);
    let dir = Path::new(case.dwh.path().unwrap()).parent().unwrap();
    fs::write(
        dir.join("id.lua"),
        r#"local history = tq.use("history")
return history.User"#,
    )
    .unwrap();
    let adapter = Path::new(env!("CARGO_BIN_EXE_typeql-lsp"))
        .parent()
        .unwrap()
        .join("examples")
        .join(format!("data_tests_sqlite{}", std::env::consts::EXE_SUFFIX));
    let adapter = adapter.to_str().unwrap();
    let read =
        |file: &str| serde_json::from_slice::<Value>(&fs::read(dir.join(file)).unwrap()).unwrap();
    let write = |file: &str, value: &Value| fs::write(dir.join(file), value.to_string()).unwrap();
    let run = |current: &Value| {
        cli(
            dir,
            current,
            &[
                "data-tests",
                "--run",
                adapter,
                "--history",
                "request.json",
                "--output",
                "history.json",
            ],
        )
    };

    case.raw
        .execute_batch("INSERT INTO USERS_V1(_batch_id,id) VALUES(1,1),(1,2),(1,3),(1,4)")
        .unwrap();
    case.publish("USERS", 1, false);
    let initial = head(&case);
    let full = success(cli(
        dir,
        &initial,
        &["data-tests", "--run", adapter, "--output", "baseline.json"],
    ));
    assert_eq!(full["jobs"], json!({}), "{full}");
    let prior = dir.join("prior.db");
    snapshot(&case, &prior);
    assert_eq!(case.run("USERS_HISTORY", &[]).plan.action, Action::Verify);
    let verified = head(&case);
    assert_eq!(
        verified["receipt"]["publication"],
        initial["receipt"]["publication"]
    );
    write(
        "request.json",
        &json!({
            "history":{"baseline":read("baseline.json")},
            "interval":interval(&initial,&[&verified])
        }),
    );
    let first = success(run(&verified));
    check_count(&first, 4);
    assert_eq!(first["transitions"], json!([]));
    let history = read("history.json");

    // A second Verify has the same publication version and size. Omitting
    // this actual predecessor must still break the receipt chain.
    let verified_copy = dir.join("verified.db");
    snapshot(&case, &verified_copy);
    assert_eq!(case.run("USERS_HISTORY", &[]).plan.action, Action::Verify);
    let repeated = head(&case);
    case.delete("USERS", 2, 3);
    case.delete("USERS", 2, 4);
    case.raw
        .execute_batch("INSERT INTO USERS_V1(_batch_id,id) VALUES(2,5)")
        .unwrap();
    case.draft("USERS", 2, false);
    let applied = case.run("USERS_HISTORY", &[]);
    assert_eq!(applied.plan.action, Action::Ingest);
    assert_eq!(applied.receipt.counters.inserted, 3);
    let current = head(&case);
    write(
        "request.json",
        &json!({
            "history":history,
            "interval":interval(&verified,&[&current])
        }),
    );
    let rejected = run(&current);
    assert!(!rejected.status.success(), "{rejected:?}");
    assert!(
        String::from_utf8_lossy(&rejected.stderr).contains("no_evidence"),
        "{rejected:?}"
    );
    assert_eq!(read("history.json"), history);

    // Retry the same saved ingest receipt. Neither deletes nor transition
    // observations may be counted twice, including on later archive replay.
    write(
        "request.json",
        &json!({
            "history":history,
            "interval":interval(&verified,&[&repeated,&current,&current])
        }),
    );
    // The request is now valid. The executor must still reject the old
    // physical snapshot left over from the first step, with the same v1.
    let stale = run(&current);
    assert!(!stale.status.success(), "{stale:?}");
    assert!(
        String::from_utf8_lossy(&stale.stderr).contains("data-tests adapter exited"),
        "{stale:?}"
    );
    assert_eq!(read("history.json"), history);
    fs::remove_file(&prior).unwrap();
    fs::rename(verified_copy, prior).unwrap();
    let result = success(run(&current));
    check_count(&result, 7);
    let transitions = result["transitions"].as_array().unwrap();
    assert_eq!(transitions.len(), 1);
    assert_eq!(transitions[0]["batch_id"], 2);
    assert_eq!(transitions[0]["operations"], 3);
    assert_eq!(transitions[0]["checked"], "states");
    let full = success(cli(
        dir,
        &current,
        &["data-tests", "--run", adapter, "--output", "full.json"],
    ));
    assert_eq!(result["acceptance"]["checks"], full["checks"]);
    let report = ["data-tests", "--report", "history.json"];
    let query = [
        "sql",
        "id.lua",
        "--json",
        "--explain-cost",
        "--statistics",
        "history.json",
    ];
    assert_eq!(success(cli(dir, &current, &report)), result);
    let sql = success(cli(dir, &current, &query));
    assert!(
        sql["search"]["cost"]["operations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|op| op["kind"] == "read"
                && op["table"] == "dwh.USERS_HISTORY"
                && op["left"] == 7),
        "{sql}"
    );

    let mut broken = read("history.json");
    broken["steps"][1]["interval"]["inputs"]["dwh.USERS_HISTORY"]["publications"]["entries"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    write("history.json", &broken);
    for args in [&report[..], &query[..]] {
        let output = cli(dir, &current, args);
        assert!(!output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("no_evidence"),
            "{output:?}"
        );
    }
}

/// One format promises a live user, the other any known one. Every branch is
/// verified against its own set.
#[test]
fn each_branch_of_a_reference_is_checked_against_the_set_it_promises() {
    let users = MODEL.replace(
        "history.User=tq.one_of{V,",
        "local E=State(\"error\")\nhistory.User=tq.one_of{V, E,",
    );
    assert_ne!(users, MODEL);
    let users = users.replace("dwh.USERS_HISTORY=h", "h:with_inverse{V, E}\ndwh.USERS_HISTORY=h");
    let model = format!(
        "{users}{}",
        r#"
local identity=tq.namespace("identity")
identity.User=history.User.key:image()
shop.User=history.User:current()
local D=tq.history{id=tq.Integer,revision=tq.Integer}
local D1,D2=D(1),D(2)
D1:declare("buyer",shop.User)
D2:declare("buyer",identity.User)
history.Deal=tq.one_of{D1,D2,D("deleted")}
local Deals=history.Deal
local d=Deals:materialized_as{database="dwh",table="DEALS_HISTORY",changes={input={database="raw",table="DEALS"}}}
d.id=Deals.key.id.key[1]
d.revision=Deals.revision
d.VERSION=Deals.version
d.GENERATION=Deals.batch.generation
d.BATCH_ID=Deals.batch.batch_id
d.BUYER=Deals.buyer.id.key[1]
dwh.DEALS_HISTORY=d
"#
    );
    let case = Case::new(&model);
    let dir = Path::new(case.dwh.path().unwrap()).parent().unwrap();
    let slice = json!({"receipt": {"plan_id": "facts"}});
    let packet = success(cli(dir, &slice, &["data-tests", "--batch"]));
    let sql = |promise: &str| {
        let checks = packet["checks"].as_array().unwrap();
        let check = checks
            .iter()
            .find(|c| c["guarantee"].as_str().unwrap().contains(promise))
            .unwrap_or_else(|| panic!("no {promise}"));
        check["evidence"]["sql"].as_str().unwrap().to_owned()
    };
    let live = sql("(BUYER) в версиях 1 входит в образ живых ключей");
    let known = sql("(BUYER) в версиях 2 входит в образ известных ключей");
    let db = rusqlite::Connection::open_in_memory().unwrap();
    // User 5 is live, 6 is deleted, 7 never arrived and the last state of 8
    // is an error.
    db.execute_batch(
        "ATTACH ':memory:' AS dwh;
         CREATE TABLE dwh.USERS_HISTORY(id,revision,VERSION);
         INSERT INTO dwh.USERS_HISTORY VALUES(5,1,1),(6,1,1),(6,2,NULL),(8,1,1),(8,2,-2);
         CREATE TABLE dwh.DEALS_HISTORY(id,revision,VERSION,BUYER);
         INSERT INTO dwh.DEALS_HISTORY VALUES
             (11,1,1,5),(12,1,1,6),(13,1,1,7),(21,1,2,5),(22,1,2,6),(23,1,2,7),(24,1,2,NULL),
             (14,1,1,8),(25,1,2,8);",
    )
    .unwrap();
    let broken = |sql: &str| {
        let mut query = db.prepare(&format!("SELECT id FROM ({sql}) ORDER BY id")).unwrap();
        let ids = query.query_map([], |row| row.get::<_, i64>(0)).unwrap();
        ids.map(Result::unwrap).collect::<Vec<_>>()
    };
    assert_eq!(broken(&live), [12, 13, 14]);
    assert_eq!(broken(&known), [23]);
}

/// Two selections of the known users, neither inside the other, beside a live
/// and a merely known user. Every format is held to its own promise only.
#[test]
fn a_selection_of_known_users_is_checked_for_its_own_format() {
    let model = format!(
        "{MODEL}{}",
        r#"
shop.User=history.User:current()
local K=history.User:known()
shop.Known=K
local D=tq.history{id=tq.Integer,revision=tq.Integer}
local D1,D2,D3,D4=D(1),D(2),D(3),D(4)
D1:declare("buyer",shop.User)
D2:declare("buyer",K)
D3:declare("buyer",K:filter(K.latest:is()))
D4:declare("buyer",K:filter(K.id.key[1]:gt(6)))
history.Deal=tq.one_of{D1,D2,D3,D4,D("deleted")}
local Deals=history.Deal
local d=Deals:materialized_as{database="dwh",table="DEALS_HISTORY",changes={input={database="raw",table="DEALS"}}}
d.id=Deals.key.id.key[1]
d.revision=Deals.revision
d.VERSION=Deals.version
d.GENERATION=Deals.batch.generation
d.BATCH_ID=Deals.batch.batch_id
d.BUYER=Deals.buyer.id.key[1]
dwh.DEALS_HISTORY=d
"#
    );
    let case = Case::new(&model);
    let dir = Path::new(case.dwh.path().unwrap()).parent().unwrap();
    let slice = json!({"receipt": {"plan_id": "facts"}});
    let packet = success(cli(dir, &slice, &["data-tests", "--batch"]));
    let db = rusqlite::Connection::open_in_memory().unwrap();
    // User 5 is live, 6 is deleted, 7 and 4 have never arrived. Every format
    // names each of them.
    db.execute_batch(
        "ATTACH ':memory:' AS dwh;
         CREATE TABLE dwh.USERS_HISTORY(id,revision,VERSION,GENERATION,BATCH_ID);
         INSERT INTO dwh.USERS_HISTORY VALUES(5,1,1,'g',1),(6,1,1,'g',1),(6,2,NULL,'g',1);
         CREATE TABLE dwh.DEALS_HISTORY(id,revision,VERSION,BUYER,GENERATION,BATCH_ID);
         INSERT INTO dwh.DEALS_HISTORY
             SELECT 10*f.v+u.v,1,f.v,u.v,'g',1
             FROM (SELECT 1 AS v UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4) f,
                  (SELECT 4 AS v UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7) u;",
    )
    .unwrap();
    let broken = |parts: [&str; 2], key: &str| {
        let checks = packet["checks"].as_array().unwrap();
        let mut found = checks.iter().filter(|c| {
            let guarantee = c["guarantee"].as_str().unwrap();
            parts.iter().all(|part| guarantee.contains(part))
        });
        let check = found.next().unwrap_or_else(|| panic!("no {parts:?}"));
        assert!(found.next().is_none(), "{parts:?}");
        let sql = check["evidence"]["sql"].as_str().unwrap_or_else(|| panic!("{check}"));
        let mut query = db.prepare(&format!("SELECT {key} FROM ({sql}) ORDER BY 1")).unwrap();
        let ids = query.query_map([], |row| row.get::<_, i64>(0)).unwrap();
        ids.map(Result::unwrap).collect::<Vec<_>>()
    };
    assert_eq!(broken(["(BUYER) в версиях 1", "живых ключей"], "id"), [14, 16, 17]);
    let selected = "принадлежит объявленному подмножеству";
    assert_eq!(broken(["buyer в версиях 3", selected], "source_key"), [35, 36]);
    assert_eq!(broken(["buyer в версиях 4", selected], "source_key"), [44, 45, 46]);
    // A plain known user is evidence itself and has nothing to violate.
    let checks = packet["checks"].as_array().unwrap();
    assert!(checks.iter().all(|c| !c["guarantee"].as_str().unwrap().contains("в версиях 2")));
}

/// Unrelated scalar types of one column leave its table without evidence and
/// do not stop the checks of the others.
#[test]
fn one_unreadable_column_does_not_stop_the_other_checks() {
    let model = MODEL
        .replace(
            "history.User=tq.one_of{V,",
            "local E=State(\"error\")\nV:declare(\"name\",tq.String)\n\
             E:declare(\"name\",tq.Integer)\nhistory.User=tq.one_of{V, E,",
        )
        .replace("dwh.USERS_HISTORY=h", "h.NAME=H.name\ndwh.USERS_HISTORY=h");
    assert!(model.contains("E:declare") && model.contains("h.NAME"));
    let case = Case::new(&model);
    let dir = Path::new(case.dwh.path().unwrap()).parent().unwrap();
    let slice = json!({"receipt": {"plan_id": "facts"}});
    let packet = success(cli(dir, &slice, &["data-tests", "--batch"]));
    let checks = packet["checks"].as_array().unwrap();
    assert!(checks.iter().any(|c| c["evidence"]["kind"] == "no_evidence"));
}
