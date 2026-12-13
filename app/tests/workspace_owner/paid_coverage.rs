//! Exercise the public protocol end to end. Only execution of the generated
//! jobs belongs to this test, using a single in-memory SQLite connection.
use super::{json, Fixture, Value};
use rusqlite::{
    functions::FunctionFlags,
    types::{Value as SqlValue, ValueRef},
    Connection,
};
use std::fs;

mod verification_history;

const MODEL: &str = r#"
local shop = tq.namespace("shop")
tq.use(shop)
tq.set_default_namespace(shop)
local dwh = tq.namespace("dwh")
shop.Deal = tq.dimension()
local Deal = shop.Deal
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("status", tq.String)
shop.Paid = Deal:filter(Deal.status:eq("paid"))

local d = Deal:materialized_as{database="main", table="DEALS", max_lag=tq.minutes(5)}
d.ID = Deal.id
d.STATUS = Deal.status
dwh.DEALS = d
local p = shop.Paid:materialized_as{database="main", table="PAID", max_lag=tq.minutes(10)}
p.ID = Deal.id
dwh.PAID = p
"#;

const SECOND_COPY: &str = r#"
local q = shop.Paid:materialized_as{database="main", table="PAID_B", max_lag=tq.minutes(10)}
q.ID = Deal.id
dwh.PAID_B = q
"#;

fn project(with_status: bool, extra: &str) -> Fixture {
    let fixture = Fixture::new();
    let model = if with_status {
        MODEL.to_owned()
    } else {
        MODEL.replace("d.STATUS = Deal.status", "")
    };
    fs::write(
        fixture.0.join("model.lua"),
        format!("{model}{extra}\nreturn true"),
    )
    .unwrap();
    fs::write(
        fixture.0.join("id.lua"),
        include_str!("../fixtures/data_cost/id.lua"),
    )
    .unwrap();
    fs::write(
        fixture.0.join("scope.json"),
        r#"{"connection":"sqlite","role":"reader","policy":"all"}"#,
    )
    .unwrap();
    fixture
}

fn cli(fixture: &Fixture, args: &[&str], slice: &str) -> Value {
    // Drain both pipes while the command runs. A batch can exceed the pipe capacity.
    let output = fixture
        .command()
        .args(args)
        .args(["--scope", "scope.json", "--slice", slice])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn batch(fixture: &Fixture, slice: &str, extra: &str) -> Value {
    let manifest = cli(fixture, &["data-tests", "--batch"], slice);
    execute_batch(fixture, slice, extra, manifest)
}

fn execute_batch(fixture: &Fixture, slice: &str, extra: &str, manifest: Value) -> Value {
    let db = Connection::open_in_memory().unwrap();
    // Bundled SQLite may lack FLOOR. Preserve exact integer keys in type checks.
    db.create_scalar_function(
        "FLOOR",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            Ok(match ctx.get_raw(0) {
                ValueRef::Integer(n) => SqlValue::Integer(n),
                ValueRef::Real(n) => SqlValue::Real(n.floor()),
                ValueRef::Null | ValueRef::Text(_) | ValueRef::Blob(_) => SqlValue::Null,
            })
        },
    )
    .unwrap();
    db.execute_batch(
        "
        CREATE TABLE DEALS(ID INTEGER, STATUS TEXT);
        INSERT INTO DEALS VALUES (1,'paid'),(2,'paid'),(3,'failed');
        CREATE TABLE PAID(ID INTEGER);
        INSERT INTO PAID VALUES (1);
    ",
    )
    .unwrap();
    db.execute_batch(extra).unwrap();
    let mut sources = json!({});
    // STATUS exists physically in every scenario. Report only columns requested
    // by the declared schema, even when the equation for STATUS was removed.
    let with_status = manifest["checks"].as_array().unwrap().iter().any(|c| {
        let schema = &c["evidence"];
        schema["kind"] == "schema"
            && schema["input"] == "main.DEALS"
            && schema["columns"].get("STATUS").is_some()
    });
    let mut results = Vec::new();
    for job in manifest["jobs"].as_array().unwrap() {
        for input in job["inputs"].as_object().unwrap().keys() {
            let columns = match input.as_str() {
                "main.PAID" | "main.PAID_B" => json!({"ID":"integer"}),
                "main.DEALS" if !with_status => json!({"ID":"integer"}),
                "main.DEALS" | "main.DEALS_A" => json!({"ID":"integer","STATUS":"string"}),
                _ => panic!("unexpected batch input {input}"),
            };
            sources[input] = json!({"slice":slice,"complete_through":1,
                "schema":{"exists":true,"columns":columns}});
        }
        assert_eq!(job["parameters"], json!([]));
        let sql = job["sql"].as_str().unwrap();
        let mut statement = db.prepare(sql).unwrap_or_else(|e| panic!("{e}: {sql}"));
        let columns = statement
            .column_names()
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let mut rows = statement.query([]).unwrap_or_else(|e| panic!("{e}: {sql}"));
        let row = rows.next().unwrap().expect("single summary row");
        let counters = (0..columns.len())
            .map(|i| row.get::<_, i64>(i).unwrap())
            .collect::<Vec<_>>();
        assert!(rows.next().unwrap().is_none(), "{sql}");
        results.push(
            json!({"job":job["id"], "fingerprint":job["fingerprint"], "slice":slice,
            "outcome":{"kind":"summary","columns":columns,"rows":[counters]}}),
        );
    }
    let run = json!({
        "version":manifest["version"],"compiler":manifest["compiler"],"model":manifest["model"],
        "dialect":manifest["dialect"],"scope":manifest["scope"],"slice":slice,
        "observed_at":1,"sources":sources,"results":results
    });
    fs::write(fixture.0.join("raw.json"), run.to_string()).unwrap();
    fs::write(
        fixture.0.join("archive.json"),
        json!({"manifest":manifest,"run":run}).to_string(),
    )
    .unwrap();
    manifest
}

// A single PAID / reference summary and a single counter per comparison,
// even if several diagnostics address that obligation.
fn comparison<'a>(manifest: &'a Value, copy: &str, reference: &str) -> &'a [Value] {
    let jobs = manifest["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|job| {
            let inputs = job["inputs"].as_object().unwrap();
            inputs.contains_key(copy) && inputs.contains_key(reference)
        })
        .collect::<Vec<_>>();
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    assert_eq!(jobs[0]["inputs"].as_object().unwrap().len(), 2);
    let columns = jobs[0]["columns"].as_array().unwrap();
    assert_eq!(columns.len(), 1);
    let checks = columns[0]["source"]["checks"].as_array().unwrap();
    assert!(!checks.is_empty());
    for id in checks {
        let check = manifest["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == *id)
            .unwrap();
        assert_eq!(check["kind"], "subset");
        assert_eq!(check["unit"], "keys");
    }
    checks
}

fn observation<'a>(manifest: &Value, report: &'a Value, input: &str, kind: &str) -> &'a Value {
    let measurements = report["observations"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| {
            m["key"]["kind"] == kind
                && manifest["jobs"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|job| job["id"] == m["job"] && job["inputs"].get(input).is_some())
        })
        .collect::<Vec<_>>();
    assert_eq!(measurements.len(), 1, "{measurements:?}");
    measurements[0]
}

fn check_copy(
    manifest: &Value,
    report: &Value,
    table: &str,
    peer_checks: &[Value],
    with_status: bool,
    complete: bool,
) {
    let input = format!("main.{table}");
    let physical = observation(manifest, report, &input, "physical");
    assert!(physical["rejection"].is_null());
    assert_eq!(physical["value"], if complete { 2 } else { 1 });
    let paid = observation(manifest, report, &input, "logical");
    assert_eq!(paid["value"], physical["value"]);
    let edge = manifest["coverage"]
        .as_array()
        .unwrap()
        .iter()
        .find(|edge| {
            edge["database"] == "main"
                && edge["table"] == table
                && edge["population"] == paid["key"]["population"]
        })
        .unwrap_or_else(|| panic!("missing {table} coverage: {}", manifest["coverage"]));
    let required = edge["prerequisites"].as_array().unwrap();
    let verdict = |id: &Value| &report["checks"][id.as_str().unwrap()];
    for id in peer_checks {
        assert!(required.contains(id), "{edge}");
        assert_eq!(verdict(id)["status"], "pass", "{report}");
    }
    if with_status {
        let checks = comparison(manifest, &input, "main.DEALS");
        assert_eq!(checks.len(), 2);
        assert_ne!(checks[0], checks[1]);
        for id in checks {
            assert!(required.contains(id), "{edge}");
            assert_eq!(
                verdict(id)["status"],
                if complete { "pass" } else { "fail" },
                "{report}"
            );
            assert_eq!(verdict(id)["violations"], if complete { 0 } else { 1 });
        }
    } else {
        // Agreement of copies cannot witness the missing derivation.
        assert!(
            manifest["checks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|check| check["kind"] == "subset"
                    && check["unit"] == "keys"
                    && check["evidence"]["kind"] == "no_evidence"
                    && required.contains(&check["id"])
                    && verdict(&check["id"])["status"] == "no_evidence"),
            "{edge}: {report}"
        );
    }
    for id in required {
        assert!(
            paid["prerequisites"].as_array().unwrap().contains(id),
            "{paid}"
        );
    }
    if complete {
        assert!(paid["rejection"].is_null(), "{paid}");
    } else {
        let blocked = &paid["rejection"]["check"];
        assert_eq!(paid["rejection"]["kind"], "prerequisite", "{paid}");
        assert!(required.contains(blocked), "{edge}: {paid}");
        assert_eq!(
            verdict(blocked)["status"],
            if with_status { "fail" } else { "no_evidence" }
        );
    }
}

fn check_slice(fixture: &Fixture, tables: &[&str], with_status: bool, complete: bool) {
    let slice = if complete { "complete" } else { "missing" };
    let mut extra = String::new();
    if complete {
        extra.push_str("INSERT INTO PAID VALUES (2);");
    }
    if tables.len() == 2 {
        extra.push_str("CREATE TABLE PAID_B AS SELECT * FROM PAID;");
    }
    let manifest = batch(fixture, slice, &extra);
    let peer = if tables.len() == 2 {
        comparison(&manifest, "main.PAID", "main.PAID_B")
    } else {
        &[]
    };
    for file in ["raw.json", "archive.json"] {
        let report = cli(fixture, &["data-tests", "--report", file], slice);
        assert!(report["rejection"].is_null(), "{report}");
        assert_eq!(report["jobs"], json!({}), "{report}");
        let deals = observation(&manifest, &report, "main.DEALS", "logical");
        assert!(deals["rejection"].is_null(), "{deals}");
        assert_eq!(deals["value"], 3);
        let paid = observation(&manifest, &report, "main.PAID", "logical");
        for table in tables {
            check_copy(&manifest, &report, table, peer, with_status, complete);
        }
        if with_status {
            // Force the alternative that computes Paid from DEALS. The copy
            // remains visible to data-tests and supplies physical statistics.
            let query = cli(
                fixture,
                &[
                    "sql",
                    "id.lua",
                    "--json",
                    "--explain-cost",
                    "--max-lag",
                    "5m",
                    "--statistics",
                    file,
                ],
                slice,
            );
            let operations = query["search"]["cost"]["operations"].as_array().unwrap();
            assert!(
                operations.iter().any(|op| op["kind"] == "read"
                    && op["table"] == "main.DEALS"
                    && op["left"] == 3),
                "{query}"
            );
            let filter = operations
                .iter()
                .find(|op| op["kind"] == "filter" && op["population"] == paid["key"]["population"])
                .unwrap_or_else(|| panic!("{query}"));
            assert_eq!(filter["left"], 3, "{query}");
            assert_eq!(filter["output"], if complete { 2 } else { 3 }, "{query}");
            assert_eq!(
                filter["basis"]
                    .as_str()
                    .unwrap()
                    .contains("logical_measurement"),
                complete,
                "{query}"
            );
        }
        // Without STATUS the scan is the only implementation. Its physical
        // cost remains known even when it cannot establish a population size.
        let query = cli(
            fixture,
            &[
                "sql",
                "id.lua",
                "--json",
                "--explain-cost",
                "--statistics",
                file,
            ],
            slice,
        );
        let operations = query["search"]["cost"]["operations"].as_array().unwrap();
        let read = operations
            .iter()
            .find(|op| {
                op["kind"] == "read" && tables.iter().any(|t| op["table"] == format!("main.{t}"))
            })
            .unwrap_or_else(|| panic!("{query}"));
        assert_eq!(read["left"], if complete { 2 } else { 1 }, "{query}");
        let basis = read["basis"].as_str().unwrap();
        assert!(basis.contains("physical_measurement"), "{query}");
        if !complete {
            assert!(!basis.contains("logical_measurement"), "{query}");
        }
    }
}

#[test]
fn incomplete_copy_blocks_only_the_dependent_population_in_reports_and_costs() {
    for with_status in [true, false] {
        for (extra, tables) in [("", &["PAID"][..]), (SECOND_COPY, &["PAID", "PAID_B"][..])] {
            let fixture = project(with_status, extra);
            if with_status {
                check_slice(&fixture, tables, with_status, true);
            }
            check_slice(&fixture, tables, with_status, false);
        }
    }
}

#[test]
fn distinct_coverage_sources_retain_independent_verdicts() {
    let fixture = project(
        true,
        r#"
local a = Deal:materialized_as{database="main", table="DEALS_A"}
a.ID = Deal.id
a.STATUS = Deal.status
dwh.DEALS_A = a
"#,
    );
    let manifest = batch(
        &fixture,
        "two-sources",
        "
        CREATE TABLE DEALS_A AS SELECT * FROM DEALS;
        UPDATE DEALS_A SET STATUS = 'failed' WHERE ID = 2;
    ",
    );
    let report = cli(
        &fixture,
        &["data-tests", "--report", "raw.json"],
        "two-sources",
    );
    for (input, expected) in [("main.DEALS", 1), ("main.DEALS_A", 0)] {
        for id in comparison(&manifest, "main.PAID", input) {
            assert_eq!(
                report["checks"][id.as_str().unwrap()]["violations"],
                expected,
                "{report}"
            );
        }
    }
}
