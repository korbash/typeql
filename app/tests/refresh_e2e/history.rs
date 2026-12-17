//! Exercise the real two-process verification protocol. The test only
//! supplies the interval and the publications persisted by refresh_sqlite.
use super::{fixture::Case, Action};
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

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
h.id=H.id
h.revision=H.revision
h.VERSION=H.version
h.GENERATION=H.batch.generation
h.BATCH_ID=H.batch.id
dwh.USERS_HISTORY=h

"#;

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
        .execute_batch("INSERT INTO USERS(_batch_id,id) VALUES(1,1),(1,2),(1,3),(1,4)")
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
        .execute_batch("INSERT INTO USERS(_batch_id,id) VALUES(2,5)")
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
