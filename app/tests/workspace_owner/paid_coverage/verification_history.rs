use super::*;

fn read(fixture: &Fixture, file: &str) -> Value {
    serde_json::from_slice(&fs::read(fixture.0.join(file)).unwrap()).unwrap()
}

fn write(fixture: &Fixture, file: &str, value: &Value) {
    fs::write(fixture.0.join(file), value.to_string()).unwrap();
}

fn interval(fixture: &Fixture, from: &str, to: &str) -> Value {
    let mut inputs = json!({});
    for table in ["DEALS", "PAID"] {
        inputs[format!("main.{table}")] = json!({
            "previous":{"database":"main","table": format!("OLD_{table}")},
            "independent":true, "single_writer":true,
            "comparison": {"previous":"sqlite-binary-v1", "current":"sqlite-binary-v1", "exact":true}
        });
    }
    json!({"scope":read(fixture, "scope.json"), "from":from,"to":to,"inputs":inputs})
}

fn extend(fixture: &Fixture, history: &mut Value, from: &str, to: &str, changes: &str) -> Value {
    let interval = interval(fixture, from, to);
    write(
        fixture,
        "request.json",
        &json!({"history":history,"interval":interval}),
    );
    let plan = cli(
        fixture,
        &["data-tests", "--batch", "--history", "request.json"],
        to,
    );
    let scoped = plan["scoped_jobs"].as_array().unwrap();
    assert!(!scoped.is_empty(), "{plan}");
    for job in plan["manifest"]["jobs"].as_array().unwrap() {
        if scoped.contains(&job["id"]) {
            assert!(
                job["columns"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|c| { c["source"]["kind"] == "violations" }),
                "{job}"
            );
        }
    }
    let extra = format!(
        "INSERT INTO PAID VALUES (2);
        CREATE TABLE OLD_DEALS AS SELECT * FROM DEALS;
        CREATE TABLE OLD_PAID AS SELECT * FROM PAID; {changes}"
    );
    execute_batch(fixture, to, &extra, plan["manifest"].clone());
    let run = read(fixture, "raw.json");
    history["steps"].as_array_mut().unwrap().push(json!({
        "interval":interval,"answer":{"plan_id":plan["plan_id"],"run":run}
    }));
    write(fixture, "chain.json", history);
    let result = cli(fixture, &["data-tests", "--report", "chain.json"], to);
    assert_eq!(result["scoped_jobs"], plan["scoped_jobs"]);
    assert_eq!(result["acceptance"]["jobs"], json!({}));
    batch(fixture, to, &extra);
    let full = cli(fixture, &["data-tests", "--report", "archive.json"], to);
    assert_eq!(result["acceptance"]["checks"], full["checks"]);
    result
}

#[test]
fn scoped_checks_replay_from_the_full_verification_for_reporting_and_planning() {
    let fixture = project(true, "");
    batch(&fixture, "a", "INSERT INTO PAID VALUES (2);");
    let mut history = json!({"baseline":read(&fixture,"archive.json"),"steps":[]});
    extend(&fixture, &mut history, "a", "b", "");
    let result = extend(
        &fixture,
        &mut history,
        "b",
        "c",
        "DELETE FROM PAID WHERE ID=2; INSERT INTO DEALS VALUES (3,'failed');",
    );
    let report = &result["acceptance"];
    assert!(report["checks"]
        .as_object()
        .unwrap()
        .values()
        .any(|c| c["status"] == "fail"));
    assert!(report["observations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|o| o["key"]["table"] == "DEALS" && o["value"] == 4 && o["rejection"].is_null()));
    let query = cli(
        &fixture,
        &[
            "sql",
            "id.lua",
            "--json",
            "--explain-cost",
            "--max-lag",
            "5m",
            "--statistics",
            "chain.json",
        ],
        "c",
    );
    assert!(
        query["search"]["cost"]["operations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|op| op["table"] == "main.DEALS" && op["left"] == 4),
        "{query}"
    );

    let reject = |history: &Value| {
        write(&fixture, "bad.json", history);
        for args in [
            &["data-tests", "--report", "bad.json"][..],
            &["sql", "id.lua", "--json", "--statistics", "bad.json"],
        ] {
            let output = fixture
                .command()
                .args(args)
                .args(["--scope", "scope.json", "--slice", "c"])
                .output()
                .unwrap();
            assert!(
                !output.status.success(),
                "accepted invalid history: {output:?}"
            );
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("no_evidence"),
                "{output:?}"
            );
        }
    };
    for (path, replacement) in [
        ("/baseline/manifest/checks/0/guarantee", json!("new rule")),
        ("/baseline/run/scope/role", json!("writer")),
        ("/steps/0/answer/plan_id", json!("old plan")),
        (
            "/steps/0/answer/run/results/0/fingerprint",
            json!("unrelated"),
        ),
        (
            "/steps/1/interval/inputs/main.PAID/independent",
            json!(false),
        ),
        ("/steps/1/interval/from", json!("a")),
        (
            "/steps/1/interval/inputs/main.PAID/comparison/current",
            json!("sqlite-nocase-v1"),
        ),
        ("/steps/1/answer/run/sources/main.DEALS/slice", json!("b")),
    ] {
        let mut bad = history.clone();
        *bad.pointer_mut(path).unwrap() = replacement;
        reject(&bad);
    }
    history["steps"].as_array_mut().unwrap().remove(0);
    reject(&history);
}

#[test]
fn full_fallback_still_requires_pinned_inputs_for_reporting_and_planning() {
    let fixture = project(true, "");
    // Keep only DEALS so no multi-input consistency check could reject the
    // answer on behalf of the single-table physical size observation.
    let (one_table, _) = MODEL.split_once("local p = shop.Paid").unwrap();
    fs::write(
        fixture.0.join("model.lua"),
        format!("{one_table}\nreturn true"),
    )
    .unwrap();
    batch(&fixture, "a", "");
    let baseline = read(&fixture, "archive.json");
    let mut interval = interval(&fixture, "a", "b");
    interval["inputs"] = json!({});
    write(
        &fixture,
        "request.json",
        &json!({"history":{"baseline":baseline},"interval":interval}),
    );
    let plan = cli(
        &fixture,
        &["data-tests", "--batch", "--history", "request.json"],
        "b",
    );
    assert_eq!(plan["scoped_jobs"], json!([]));
    execute_batch(&fixture, "b", "", plan["manifest"].clone());
    let mut history = json!({"baseline":baseline,"steps":[{
        "interval":interval,"answer":{"plan_id":plan["plan_id"],"run":read(&fixture,"raw.json")}
    }]});
    write(&fixture, "chain.json", &history);
    cli(&fixture, &["data-tests", "--report", "chain.json"], "b");
    history["steps"][0]["answer"]["run"]["sources"] = json!({});
    write(&fixture, "chain.json", &history);
    for args in [
        &["data-tests", "--report", "chain.json"][..],
        &["sql", "id.lua", "--json", "--statistics", "chain.json"],
    ] {
        let output = fixture
            .command()
            .args(args)
            .args(["--scope", "scope.json", "--slice", "b"])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("unconfirmed current input versions"),
            "{output:?}"
        );
    }
}

#[test]
fn failed_or_unattested_checks_require_full_work() {
    let fixture = project(true, "");
    batch(&fixture, "a", "");
    let baseline = read(&fixture, "archive.json");
    let mut interval = interval(&fixture, "a", "b");
    let generate = |interval: &Value| {
        write(
            &fixture,
            "request.json",
            &json!({"history":{"baseline":baseline},"interval":interval}),
        );
        cli(
            &fixture,
            &["data-tests", "--batch", "--history", "request.json"],
            "b",
        )
    };
    let plan = generate(&interval);
    let scoped = plan["scoped_jobs"].as_array().unwrap();
    assert!(plan["manifest"]["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|job| job["inputs"].as_object().unwrap().len() == 2 && !scoped.contains(&job["id"])));
    // Unchanged values such as 'A' and 'a' can collide under a new collation.
    // Even an unchanged NOCASE collation can hide a case-sensitive edit.
    for comparison in [
        Value::Null,
        json!({"previous":"binary","current":"nocase","exact":true}),
        json!({"previous":"nocase","current":"nocase","exact":false}),
        json!({"previous":"","current":"","exact":true}),
    ] {
        let mut unknown = interval.clone();
        for input in unknown["inputs"].as_object_mut().unwrap().values_mut() {
            input["comparison"] = comparison.clone();
        }
        let full = generate(&unknown);
        assert_eq!(full["scoped_jobs"], json!([]));
        assert_eq!(full["manifest"]["jobs"], baseline["manifest"]["jobs"]);
    }
    interval["inputs"]["main.PAID"]["single_writer"] = json!(false);
    interval["inputs"]
        .as_object_mut()
        .unwrap()
        .remove("main.DEALS");
    let full = generate(&interval);
    assert_eq!(full["scoped_jobs"], json!([]));
    assert_eq!(full["manifest"]["jobs"], baseline["manifest"]["jobs"]);
}
