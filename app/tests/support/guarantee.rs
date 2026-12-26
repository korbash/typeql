use super::*;

#[path = "guarantee/identity.rs"]
mod identity;

#[path = "guarantee/mixed_sources.rs"]
mod mixed_sources;

#[path = "guarantee/set_union.rs"]
mod set_union;

#[path = "guarantee/forward.rs"]
mod forward;

#[test]
fn guarantee_belongs_to_one_declaration_and_requires_an_exact_true_option() {
    let source = r#"
local n=tq.namespace("items")
tq.use(n)
tq.set_default_namespace(n)
n.Item=tq.dimension{key=tq.Integer}
local Item=n.Item
Item:declare("label",tq.String)
Item:declare("opt",tq.String | nil)
Item.code=Item.label:lower()
Item.other=Item.label:lower()
Item.code:guarantee{inverse=true}
Item.roundtrip=Item.code:inverse(Item.code)
"#;
    let model = Model::new(&[("model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    for (from, to, expected) in [
        ("Item.code:inverse", "Item.other:inverse", "not invertible"),
        ("{inverse=true}", "{inverse=false}", "inverse = true"),
        ("{inverse=true}", "{}", "inverse = true"),
        ("{inverse=true}", "{inverse=true, extra=true}", "extra"),
        (
            "Item.code:guarantee",
            "Item.label:lower():guarantee",
            "named metric",
        ),
        (
            "Item.code:guarantee",
            "Item:filter(Item.label:eq('x')).code:guarantee",
            "exact declaration domain",
        ),
        (
            "Item.code=Item.label:lower()",
            "Item.code=Item.opt",
            "cannot return null",
        ),
        ("Item.code:guarantee{inverse=true}", "", "not invertible"),
        (
            "Item.code:guarantee",
            "Item.code:guarantee{inverse=true}\nItem.code:guarantee",
            "already declared",
        ),
    ] {
        let report = model.save("model.lua", &source.replace(from, to));
        assert!(
            messages(&report["errors"]).any(|s| s.contains(expected)),
            "{to} {:?}",
            report["errors"]
        );
        assert_errors(&model.save("model.lua", source), &[]);
    }
}

const UNION: &str = r#"
local n = tq.namespace("items")
local t = tq.namespace("store")
tq.set_default_namespace(n)
tq.use(n)
n.A = tq.dimension{key=tq.Integer}
n.B = tq.dimension{key=tq.Integer}
local A,B = n.A,n.B
A:declare("number",tq.Integer)
B:declare("token",tq.Integer)
local ta=A:materialized_as{database="fixture",table="A"}
ta.K=A.id.key[1]
ta.N=A.number
t.a=ta
local tb=B:materialized_as{database="fixture",table="B"}
tb.K=B.id.key[1]
tb.N=B.token
t.b=tb
n.All=tq.one_of{A,B}
local All=n.All
All.identifier=All:case{{All:is(A),tq.tuple{source="a",native_id=A.number}},{All:is(B),tq.tuple{source="b",native_id=B.token}}}
All.identifier:guarantee{inverse=true}
All.label=All:case{{All:is(A),A.id.key[1]},{All:is(B),B.id.key[1]}}
n.Link=tq.dimension{key=tq.Integer}
local L=n.Link
L:declare("target",n.All|nil)
local l=L:materialized_as{database="fixture",table="L"}
l.K=L.id.key[1]
l.S=L.target.identifier.source
l.X=L.target.identifier.native_id
t.links=l
L:require_storage()
local out=L:with_namespace(tq.file_namespace("out"))
out.key=L.id.key[1]
out.match=L.target.label
return out
"#;

fn data() -> Value {
    json!([
        {"database":"fixture","name":"A","fields":[{"name":"K","kind":"integer"},{"name":"N","kind":"integer"}],"rows":[{"K":1,"N":7}]},
        {"database":"fixture","name":"B","fields":[{"name":"K","kind":"integer"},{"name":"N","kind":"integer"}],"rows":[{"K":2,"N":7}]},
        {"database":"fixture","name":"L","fields":[{"name":"K","kind":"integer"},{"name":"S","kind":"string"},{"name":"X","kind":"integer"}],
            "rows":[{"K":1,"S":"a","X":7},{"K":2,"S":"b","X":7},{"K":3,"S":"a","X":8},{"K":4,"S":"a"},{"K":5,"X":7},{"K":6}]}
    ])
}

fn execute(sql: &str, tables: Value, expected: Value) {
    assert_eq!(
        sql_execution::check(
            &json!({"tables":tables,
        "queries":[{"name":"inverse guarantee","sql":sql,"parameters":[],"expected":expected}]}),
            false
        ),
        1,
        "{sql}"
    );
}

#[test]
fn one_of_key_recovers_optional_references_from_two_roles_and_rejects_mixed_types() {
    let path = "demo/model.lua";
    let model = Model::new(&[(path, UNION)]);
    assert_errors(&model.rebuild(), &[]);
    let query = model.command(&["sql", path]);
    assert!(
        query.status.success(),
        "{}",
        String::from_utf8_lossy(&query.stderr)
    );
    execute(
        &String::from_utf8(query.stdout).unwrap(),
        data(),
        json!([
            {"key":1,"match":1},{"key":2,"match":2},
            {"key":3,"match":null},{"key":4,"match":null},
            {"key":5,"match":null},{"key":6,"match":null}
        ]),
    );
    let direct = UNION.replace(
        "out.match=L.target.label",
        r#"out.match=All.identifier:inverse(tq.tuple{source="a",native_id=L.id.key[1]+6}).label"#,
    );
    assert_errors(&model.save(path, &direct), &[]);
    let query = model.command(&["sql", path]);
    assert!(
        query.status.success(),
        "{}",
        String::from_utf8_lossy(&query.stderr)
    );
    execute(
        &String::from_utf8(query.stdout).unwrap(),
        data(),
        json!([
            {"key":1,"match":1},{"key":2,"match":null},
            {"key":3,"match":null},{"key":4,"match":null},
            {"key":5,"match":null},{"key":6,"match":null}
        ]),
    );
    let mixed = UNION.replace(r#""token",tq.Integer"#, r#""token",tq.String"#);
    let errors = model.save(path, &mixed);
    assert!(
        messages(&errors["errors"]).any(|s| s.contains("native_id") && s.contains("one type")),
        "{:?}",
        errors["errors"]
    );
}

#[test]
fn union_contracts_check_all_rows_across_variants_before_any_lookup() {
    let source = format!(
        r#"{}
All.serial=All:case{{{{All:is(A),A.number}},{{All:is(B),B.token}}}}
All.serial:guarantee{{inverse=true}}
"#,
        UNION.split_once("n.Link=").unwrap().0
    );
    let model = Model::new(&[("model.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    let output = model.command(&["data-tests"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let catalog: Value = serde_json::from_slice(&output.stdout).unwrap();
    let query = |name: &str| {
        let item = catalog
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["subject"] == name && t["check"] == "unique")
            .unwrap();
        assert_eq!(item["outcome"], "query", "{item}");
        item["sql"].as_str().unwrap()
    };
    execute(query("items.identifier"), data(), json!([]));
    let mut broken = data();
    broken[0]["rows"]
        .as_array_mut()
        .unwrap()
        .push(json!({"K":3}));
    execute(
        query("items.serial"),
        broken,
        json!([
            {"missing":false,"occurrences":2},{"missing":true,"occurrences":1}
        ]),
    );
    fs::write(
        model.0.join("scope.json"),
        r#"{"connection":"fixture","role":"reader","policy":"test-isolated"}"#,
    )
    .unwrap();
    let batch = model.command(&["data-tests", "--batch", "--scope", "scope.json"]);
    assert!(
        batch.status.success(),
        "{}",
        String::from_utf8_lossy(&batch.stderr)
    );
    let batch: Value = serde_json::from_slice(&batch.stdout).unwrap();
    for name in ["items.serial", "items.identifier"] {
        let check = batch["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["guarantee"].as_str().unwrap().contains(name))
            .unwrap();
        assert!(
            check["evidence"].to_string().contains("UNION ALL"),
            "{check}"
        );
    }
}

#[test]
fn the_same_key_rule_applies_at_declaration_and_on_a_published_property() {
    for call in [r#", {inverse=true})"#, ")\nD.key:guarantee{inverse=true}"] {
        for (ty, path) in [
            ("tq.Integer | tq.String", "key"),
            (
                "tq.product{group=tq.product{code=tq.Number | tq.String}}",
                "group.code",
            ),
            (
                "tq.product{left=tq.String} | tq.product{right=tq.String}",
                "key",
            ),
        ] {
            let source = format!(
                r#"
local n=tq.namespace("items")
n.Device=tq.dimension{{key=tq.Integer}}
local D=n.Device:with_namespace(n)
D:declare("key", {ty}{call}
"#
            );
            let model = Model::new(&[("model.lua", &source)]);
            let report = model.rebuild();
            assert!(
                messages(&report["errors"]).any(|s| s.contains(path) && s.contains("one type")),
                "{source}: {:?}",
                report["errors"]
            );
        }
    }
}

#[test]
fn an_unimplemented_formula_does_not_certify_its_own_inverse() {
    let source = r#"
local n=tq.namespace("items")
n.Device=tq.dimension{key=tq.Integer}
local D=n.Device:with_namespace(n)
D:declare("label",tq.String)
D.code=D.label:lower()
D.code:guarantee{inverse=true}
"#;
    let model = Model::new(&[("model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let output = model.command(&["data-tests"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let checks: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(checks[0]["subject"], "items.code");
    assert_eq!(checks[0]["outcome"], "no_evidence");
    assert!(checks[0]["sql"].is_null());
}
