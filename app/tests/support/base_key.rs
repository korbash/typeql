use super::*;

const ROOT: &str = r#"
local n = tq.namespace("registry")
tq.use(n)
tq.set_default_namespace(n)
n.Item = tq.dimension()
n.Other = tq.dimension()
n.Specific = tq.dimension(n.Item)
n.Token = tq.dimension(tq.String)
n.Alias = n.Item
local D = n.Item
D:declare("serial", tq.Integer, {inverse = true})
D:declare("alternative", tq.product{link=n.Other, pair=tq.product{a=tq.Integer | nil}}, {inverse=true})
"#;

#[test]
fn local_key_is_a_total_injection_with_one_flat_primitive_layout() {
    let path = "root.lua";
    let model = Model::new(&[(path, ROOT)]);
    assert_errors(&model.rebuild(), &[]);
    for dtype in [
        "tq.Integer",
        "tq.Unit",
        "tq.Bool",
        "tq.Date",
        "n.Token",
        "tq.Integer * tq.String * tq.Number",
        "tq.product{zone=tq.String,seq=tq.Integer}",
        "tq.product{v=tq.Integer} | tq.product{v=tq.Number}",
    ] {
        let declaration = format!(
            "{ROOT}\nD:declare('code',{dtype},{{key=true}})\nD.again = D.code:inverse(D.code)"
        );
        assert_errors(&model.save(path, &declaration), &[]);
    }
    for dtype in [
        "tq.String | nil",
        "tq.Number | tq.String",
        "n.Other",
        "tq.product{zone=tq.String | nil,seq=tq.Integer}",
        "tq.product{zone=tq.String,seq=n.Other}",
        "tq.product{zone=tq.String,seq=tq.product{x=tq.Number}}",
        "tq.product{zone=tq.String,seq=tq.Unit}",
        "tq.product{zone=tq.Number} | tq.product{seq=tq.Number}",
        "tq.product{seq=tq.Number} | tq.product{seq=tq.String}",
    ] {
        let declaration = format!("{ROOT}\nD:declare('code',{dtype},{{key=true}})");
        let report = model.save(path, &declaration);
        assert!(
            messages(&report["errors"]).any(|s| s.contains("key = true")),
            "{dtype}: {}",
            report["errors"]
        );
    }
}

#[test]
fn base_key_is_unique_across_aliases_and_cannot_be_overridden() {
    let path = "root.lua";
    let valid =
        format!("{ROOT}\nD:declare('code',tq.String,{{key=true, inverse=true, doc='code'}})");
    let model = Model::new(&[(path, &valid)]);
    assert_errors(&model.rebuild(), &[]);
    for (receiver, option, expected) in [
        ("D", "key=true", "duplicate"),
        (
            "n.Alias:with_namespace(tq.namespace('extra'))",
            "key=true",
            "duplicate",
        ),
        ("n.Specific", "key=true", "independent root"),
        ("n.Token", "key=true", "independent root"),
        ("n.Other", "key=true, when=true", "when"),
        ("n.Other", "key=true, inverse=false", "inverse"),
        ("n.Other", "key='yes'", "boolean"),
    ] {
        let declaration = format!("{valid}\n{receiver}:declare('another',tq.String,{{{option}}})");
        let report = model.save(path, &declaration);
        assert!(
            messages(&report["errors"]).any(|s| s.contains(expected)),
            "{receiver} {option}: {}",
            report["errors"]
        );
        assert_errors(&model.save(path, &valid), &[]);
    }
}

#[test]
fn explicitly_selected_key_changes_the_recovery_and_enforces_uniqueness() {
    let first = r#"
local n, db = tq.namespace("registry"), tq.namespace("store")
tq.use(n)
n.Item = tq.dimension()
local D = n.Item:with_namespace(n)
D:declare("serial",tq.Integer,{inverse=true})
D:declare("code",tq.String,{key=true})
local t = n.Item:materialized_as{database="main",table="CODES"}
t.S = D.serial
t.C = D.code
db.Codes = t
D:require_storage{from={db.Codes}}
"#;
    let model = Model::new(&[("model.lua", first)]);
    let identity = || {
        let output = model.command(&["schema"]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let tables: Value = serde_json::from_slice(&output.stdout).unwrap();
        tables[0]["recoveries"][0]["identity"].clone()
    };
    assert_errors(&model.rebuild(), &[]);
    assert_eq!(identity(), "code");
    let second = first
        .replace("Integer,{inverse", "Integer,{key")
        .replace("String,{key", "String,{inverse");
    assert_errors(&model.save("model.lua", &second), &[]);
    assert_eq!(identity(), "serial");
    assert_errors(&model.save("model.lua", first), &[]);
    assert_eq!(identity(), "code");
    let catalog = first.replace(
        r#"n.Item:materialized_as{database="main",table="CODES"}"#,
        "tq.catalog{schema=n.Item,rows={{S=1,C='x'},{S=2,C='x'}}}",
    );
    let report = model.save("model.lua", &catalog);
    assert!(
        messages(&report["errors"]).any(|s| s.contains("Item.code") && s.contains("повторяется")),
        "{report}"
    );
}

#[test]
fn a_hidden_key_rechecks_a_saved_fixed_bundle_when_added_and_withdrawn() {
    let storage = r#"
local n = tq.namespace("registry")
n.Item = tq.dimension()
local D = n.Item:with_namespace(n)
D:declare("serial", tq.Integer, {inverse=true})
local t = n.Item:materialized_as{database="main", table="SERIALS"}
t.N = D.serial
local db = tq.namespace("warehouse")
db.Serials = t
D:require_storage{from={db.Serials}}
"#;
    let declaration = r#"
local n = tq.namespace("registry")
n.Item:with_namespace(tq.namespace("hidden")):declare("code",tq.String,{key=true})
"#;
    let model = Model::new(&[("a.lua", storage), ("b.lua", "return true")]);
    assert_errors(&model.rebuild(), &[]);
    let edit = model.save("b.lua", declaration);
    assert_eq!(edit["attempt"]["modules"], json!(["b"]));
    assert!(messages(&edit["errors"]).any(|s| s.contains("Item.code")), "{edit}");
    let removed = model.save("b.lua", "return true");
    assert_eq!(removed["attempt"]["modules"], json!(["b"]));
    assert_errors(&removed, &[]);
}

#[test]
fn a_key_follows_type_and_root_rebinding_without_reexecuting_its_declaration() {
    let roots = r#"
local n = tq.namespace("registry")
n.Item = tq.dimension()
n.Other = tq.dimension()
n.Specific = tq.dimension(n.Item)
n.Alias = n.Item
n.Code = tq.dimension(tq.String)
"#;
    let field = r#"
local n = tq.namespace("registry")
n.Alias:with_namespace(n):declare("code", n.Code, {key=true})
"#;
    let second = r#"
local n = tq.namespace("registry")
n.Other:with_namespace(tq.namespace("extra")):declare("seq", tq.Integer, {key=true})
"#;
    let model = Model::new(&[("a.lua", roots), ("b.lua", field), ("c.lua", second)]);
    assert_errors(&model.rebuild(), &[]);
    for (from, to, cause) in [
        ("tq.dimension(tq.String)", "tq.dimension()", "primitive"),
        (
            "n.Alias = n.Item",
            "n.Alias = n.Specific",
            "independent root",
        ),
        ("n.Alias = n.Item", "n.Alias = n.Other", "duplicate"),
    ] {
        let changed = model.save("a.lua", &roots.replace(from, to));
        assert_eq!(changed["attempt"]["modules"], json!(["a"]));
        assert!(
            messages(&changed["errors"]).any(|s| s.contains(cause)),
            "{}",
            changed["errors"]
        );
        assert_errors(&model.save("a.lua", roots), &[]);
    }
    // The second alias initially collides in a single module. It must
    // recover when its root changes without executing that module again.
    let both = format!("{field}\n{second}");
    let joined = roots.replace("n.Alias = n.Item", "n.Alias = n.Other");
    let model = Model::new(&[("a.lua", &joined), ("b.lua", &both)]);
    let error = model.rebuild();
    assert!(messages(&error["errors"]).any(|s| s.contains("duplicate")));
    let repaired = model.save("a.lua", roots);
    assert_eq!(repaired["attempt"]["modules"], json!(["a"]));
    assert_errors(&repaired, &[]);
}

#[test]
fn joins_and_inverse_lookups_by_an_alternative_still_return_the_local_key() {
    let source = r#"
local n, db = tq.namespace("registry"), tq.namespace("store")
tq.use(n)
tq.set_default_namespace(n)
n.Item = tq.dimension()
local D = n.Item
D:declare("serial", tq.Integer, {inverse = true})
D:declare("code", tq.String, {key = true})
D:declare("label", tq.String)
local codes = D:materialized_as{database="main", table="CODES"}
codes.N = D.serial
codes.C = D.code
db.Codes = codes
local labels = D:materialized_as{database="main", table="LABELS"}
labels.N = D.serial
labels.L = D.label
db.Labels = labels
D:require_storage{from={db.Codes, db.Labels}}
n.Line = tq.dimension()
local L = n.Line
L:declare("number", tq.Integer, {key = true})
L:declare("item", D | nil)
local lines = L:materialized_as{database="main", table="LINES"}
lines.K = L.number
lines.N = L.item.serial
db.Lines = lines
L:require_storage()
local out = L:with_namespace(tq.file_namespace("out"))
out.row = L.number
out.item = L.item.code
out.identity = L.item:id()
out.canonical = L.item:id():eq(D.code:inverse("sku-b"):id())
out.same = L.item:eq(D.code:inverse("sku-b"))
out.label = L.item.label
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let output = model.command(&["sql", "demo/model.lua"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let sql = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        sql_execution::check(
            &json!({
                "tables":[
                    {"database":"main","name":"CODES","fields":[{"name":"N","kind":"integer"},{"name":"C","kind":"string"}],"rows":[{"N":11,"C":"sku-a"},{"N":22,"C":"sku-b"}]},
                    {"database":"main","name":"LABELS","fields":[{"name":"N","kind":"integer"},{"name":"L","kind":"string"}],"rows":[{"N":22,"L":"beta"},{"N":11,"L":"alpha"}]},
                    {"database":"main","name":"LINES","fields":[{"name":"K","kind":"integer"},{"name":"N","kind":"integer"}],"rows":[{"K":1,"N":22},{"K":2,"N":11},{"K":3,"N":99},{"K":4}]}
                ],
                "queries":[{"name":"canonical keys", "sql":sql, "parameters":[], "expected":[
                    {"row":1,"item":"sku-b","identity":r#"{"type":{"@base":["registry","Item"]},"key":["sku-b"]}"#,"canonical":true,"label":"beta","same":true},
                    {"row":2,"item":"sku-a","identity":r#"{"type":{"@base":["registry","Item"]},"key":["sku-a"]}"#,"canonical":false,"label":"alpha","same":false},
                    {"row":3,"item":null,"identity":r#"{"type":"Null","key":[]}"#,"canonical":false,"label":null,"same":null},
                    {"row":4,"item":null,"identity":r#"{"type":"Null","key":[]}"#,"canonical":false,"label":null,"same":null}
                ]}]
            }),
            false
        ),
        1,
        "{sql}"
    );
}
