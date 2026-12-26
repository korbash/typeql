use super::*;

const INPUT: &str = r#"
local n=tq.namespace("trade")
tq.use(n)
tq.set_default_namespace(n)
n.Item=tq.dimension{key=tq.Integer}
local I=n.Item
I:declare("a",tq.Integer | nil)
I:declare("b",tq.Integer | nil)
local t=I:materialized_as{database="fixture",table="ITEMS"}
t.K=I.id.key[1]
t.A=I.a
t.B=I.b
tq.namespace("physical").items=t
local left=I:filter(I.id.key[1]:lte(2))
local right=I:filter(I.id.key[1]:gte(2))
"#;

fn items() -> Value {
    json!([{"database":"fixture","name":"ITEMS",
            "fields":[{"name":"K","kind":"integer"},{"name":"A","kind":"integer"},{"name":"B","kind":"integer"}],
            "rows":[{"K":1,"A":7},{"K":2,"A":7,"B":7},{"K":3,"B":8},{"K":4}]}])
}

fn output(model: &Model, args: &[&str]) -> String {
    let response = model.command(args);
    assert!(
        response.status.success(),
        "{}",
        String::from_utf8_lossy(&response.stderr)
    );
    String::from_utf8(response.stdout).unwrap()
}

fn partitions(model: &Model) -> Vec<Value> {
    let tests: Vec<Value> = serde_json::from_str(&output(model, &["data-tests"])).unwrap();
    tests
        .into_iter()
        .filter(|test| test["check"] == "partition")
        .collect()
}

#[test]
fn ordinary_union_deduplicates_filters_images_and_defined_facts() {
    let source = format!(
        r#"{INPUT}
local result=tq.Unit:with_namespace(tq.file_namespace("out"))
result.filters=((left | right) | left):count()
result.images=(I.a:image() | I.b:image()):count()
result.defined=(I.a:defined() | I.b:defined()):count()
result.metrics=(I.a | I.b):count()
return result
"#
    );
    let model = Model::new(&[("model.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = output(&model, &["sql", "model.lua"]);
    execute(
        &sql,
        items(),
        json!([{"filters":4,"images":2,"defined":3,"metrics":3}]),
    );
    assert!(partitions(&model).is_empty());
}

#[test]
fn one_of_checks_intersections_on_unique_facts_and_survives_rebuild() {
    let source = format!(
        r#"{INPUT}
n.Chosen=tq.one_of{{left,right}}
n.Alias=n.Chosen
n.ByValue=tq.one_of{{I.a:image(),I.b:image()}}
n.Repeated=tq.one_of{{left,left}}
"#
    );
    let model = Model::new(&[("model.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    let checks = partitions(&model);
    assert_eq!(checks.len(), 3, "{checks:?}");
    for check in &checks {
        assert_eq!(check["outcome"], "query", "{check}");
        let expected = if check["subject"] == "trade.Repeated" {
            json!([{"branches":2},{"branches":2}])
        } else {
            json!([{"branches":2}])
        };
        execute(check["sql"].as_str().unwrap(), items(), expected);
        if check["subject"] == "trade.Chosen" {
            // A duplicate stored key is an independent row-key violation.
            // Two occurrences in the same branch do not break one_of.
            let mut rows = items();
            rows[0]["rows"] = json!([{"K":1},{"K":1},{"K":3}]);
            execute(check["sql"].as_str().unwrap(), rows, json!([]));
        }
    }
    fs::write(
        model.0.join("scope.json"),
        r#"{"connection":"fixture","role":"reader","policy":"test-isolated"}"#,
    )
    .unwrap();
    let batch: Value = serde_json::from_str(&output(
        &model,
        &["data-tests", "--batch", "--scope", "scope.json"],
    ))
    .unwrap();
    let contracts = batch["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["kind"] == "partition")
        .collect::<Vec<_>>();
    assert_eq!(contracts.len(), 3);
    for contract in contracts {
        assert_eq!(contract["unit"], "facts");
        assert!(contract["evidence"]["sql"].is_string(), "{contract}");
    }
    let ordinary = format!("{INPUT}\nn.Chosen=left | right");
    assert_errors(&model.save("model.lua", &ordinary), &[]);
    assert!(partitions(&model).is_empty());
}

#[test]
fn disjoint_roots_need_no_storage_and_missing_witnesses_are_explicit() {
    let source = format!(
        r#"{INPUT}
n.Other=tq.dimension{{key=tq.Integer}}
n.Safe=tq.one_of{{I,n.Other}}
n.Unknown=tq.one_of{{n.Other,n.Other}}
n.Mixed=tq.one_of{{left,right,n.Other}}
local nested=tq.one_of{{I.a,I.b}}
n.Population=nested | n.Other
"#
    );
    let model = Model::new(&[("model.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    let checks = partitions(&model);
    assert_eq!(checks.len(), 3, "{checks:?}");
    for check in &checks {
        match check["subject"].as_str().unwrap() {
            "trade.Unknown" => assert_eq!(check["outcome"], "no_evidence", "{check}"),
            "trade.Mixed" | "one_of" => execute(
                check["sql"].as_str().unwrap_or_else(|| panic!("{check}")),
                items(),
                json!([{"branches":2}]),
            ),
            _ => panic!("unexpected partition {check}"),
        }
    }
}

#[test]
fn disjointness_counts_shared_local_keys_separately_for_each_root() {
    let source = UNION.replace("return out", "n.Typed=tq.one_of{A,B,A,B}");
    let model = Model::new(&[("model.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    let checks = partitions(&model);
    assert_eq!(checks.len(), 1, "{checks:?}");
    let mut rows = data();
    rows[1]["rows"][0]["K"] = json!(1);
    execute(
        checks[0]["sql"].as_str().unwrap(),
        rows,
        json!([{"branches":2},{"branches":2}]),
    );
}

#[test]
fn nullable_tuple_roles_are_facts_and_multiple_overlaps_count_once() {
    let source = format!(
        r#"{INPUT}
local first=tq.tuple{{value=I.a}}:image()
local second=tq.tuple{{value=I.b}}:image()
n.ByKey=tq.one_of{{first,second,first}}
local result=tq.Unit:with_namespace(tq.file_namespace("out"))
result.keys=(first | second):count()
return result
"#
    );
    let model = Model::new(&[("model.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    execute(
        &output(&model, &["sql", "model.lua"]),
        items(),
        json!([{"keys":3}]),
    );
    let checks = partitions(&model);
    assert_eq!(checks.len(), 1, "{checks:?}");
    // Both the tuple containing NULL and the tuple containing 7
    // occur in all three operands. Only the second contains 8.
    execute(
        checks[0]["sql"].as_str().unwrap(),
        items(),
        json!([{"branches":3},{"branches":3}]),
    );
}
