use super::*;

const ROOT: &str = r#"
local n = tq.namespace("registry")
tq.use(n)
tq.set_default_namespace(n)
n.Item = tq.dimension{key=tq.Integer}
n.Other = tq.dimension{key=tq.String}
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
        let declaration = format!("{ROOT}\nn.Keyed = tq.dimension{{key={dtype}}}");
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
        let declaration = format!("{ROOT}\nn.Keyed = tq.dimension{{key={dtype}}}");
        let report = model.save(path, &declaration);
        assert!(
            messages(&report["errors"]).any(|s| s.contains("dimension key")),
            "{dtype}: {}",
            report["errors"]
        );
    }
}

#[test]
fn base_key_is_mandatory_and_cannot_be_overridden() {
    let path = "root.lua";
    let model = Model::new(&[(path, ROOT)]);
    assert_errors(&model.rebuild(), &[]);
    for (invalid, expected) in [
        ("n.Bad = tq.dimension()", "expects {key"),
        ("n.Bad = tq.dimension{}", "requires a key type"),
        ("n.Bad = tq.dimension{key=false}", "requires a key type"),
        (
            "n.Bad = tq.dimension{key=tq.Integer, extra=5}",
            "unknown tq.dimension option extra",
        ),
        (
            "n.Bad = tq.dimension(n.Item, {key=tq.String})",
            "expects {key",
        ),
        ("local unbound = tq.dimension{key=n.Item}", "dimension key"),
        (
            "D:declare('another', tq.String, {key=true})",
            "unknown declare option key",
        ),
        ("n.Alias:declare('id', tq.String)", "id is reserved"),
        ("n.Specific:declare('id', tq.String)", "id is reserved"),
        ("n.Token:declare('id', tq.String)", "id is reserved"),
        ("D.id = D.serial", "id is reserved"),
        (
            "n.Alias:with_namespace(tq.namespace('extra')).id = D.serial",
            "id is reserved",
        ),
        ("n.Specific.id = D.serial", "id is reserved"),
        (
            "local orders = D.serial:image()\norders.id = D.serial",
            "id is reserved",
        ),
    ] {
        let report = model.save(path, &format!("{ROOT}\n{invalid}"));
        assert!(
            messages(&report["errors"]).any(|s| s.contains(expected)),
            "{invalid}: {}",
            report["errors"]
        );
        assert_errors(&model.save(path, ROOT), &[]);
    }
}

#[test]
fn constructor_keeps_the_options_at_creation_and_supports_local_aliases() {
    let source = r#"
local n = tq.namespace("registry")
local options = {key=tq.product{zone=tq.String,seq=tq.Integer}}
local root = tq.dimension(options)
local child = tq.dimension(root)
options.key = tq.String | nil
n.Root = root
n.Specific = child
n.Alias = n.Root
"#;
    let model = Model::new(&[("model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
}

#[test]
fn a_key_follows_type_rebinding_without_reexecuting_its_declaration() {
    let roots = r#"
local n = tq.namespace("registry")
n.Code = tq.dimension(tq.String)
"#;
    let fields = r#"
local n = tq.namespace("registry")
n.Item = tq.dimension{key=n.Code}
n.Alias = n.Item
n.Specific = tq.dimension(n.Alias)
"#;
    let model = Model::new(&[("a.lua", roots), ("b.lua", fields)]);
    assert_errors(&model.rebuild(), &[]);
    let changed = model.save(
        "a.lua",
        &roots.replace("tq.dimension(tq.String)", "tq.dimension{key=tq.String}"),
    );
    assert_eq!(changed["attempt"]["modules"], json!(["a"]));
    assert!(
        messages(&changed["errors"]).any(|s| s.contains("primitive")),
        "{}",
        changed["errors"]
    );
    let repaired = model.save("a.lua", roots);
    assert_eq!(repaired["attempt"]["modules"], json!(["a"]));
    assert_errors(&repaired, &[]);
}

#[test]
fn local_key_stays_available_through_a_restricted_view_and_catalog_validation() {
    let source = r#"
local n, db = tq.namespace("registry"), tq.namespace("store")
tq.use(n)
n.Item = tq.dimension{key=tq.String}
local D = n.Item:with_namespace(n)
D:declare("serial",tq.Integer,{inverse=true})
local t = n.Item:materialized_as{database="main",table="CODES"}
t.S = D.serial
t.C = D.id.key[1]
db.Codes = t
D:require_storage{from={db.Codes}}
"#;
    let model = Model::new(&[("model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let output = model.command(&["schema"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let tables: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(tables[0]["recoveries"][0]["identity"], "id.key");
    let catalog = source.replace(
        r#"n.Item:materialized_as{database="main",table="CODES"}"#,
        "tq.catalog{schema=n.Item,rows={{S=1,C='x'},{S=2,C='x'}}}",
    );
    let report = model.save("model.lua", &catalog);
    assert!(
        messages(&report["errors"])
            .any(|s| s.contains("повторяется") && s.contains("id.key") && !s.contains("@key")),
        "{report}"
    );
    assert_errors(&model.save("model.lua", source), &[]);
}

#[test]
fn a_hidden_key_rechecks_a_saved_fixed_bundle_when_the_layout_changes() {
    let root = r#"
local n = tq.namespace("registry")
n.Item = tq.dimension{key=tq.Integer}
"#;
    let storage = r#"
local n = tq.namespace("registry")
local D = n.Item:with_namespace(n)
D:declare("serial", tq.Integer, {inverse=true})
local t = n.Item:materialized_as{database="main", table="SERIALS"}
t.N = D.serial
t.K = D.id.key[1]
local db = tq.namespace("warehouse")
db.Serials = t
D:require_storage{from={db.Serials}}
"#;
    let model = Model::new(&[("a.lua", root), ("b.lua", storage)]);
    assert_errors(&model.rebuild(), &[]);
    let edit = model.save("a.lua", &root.replace("tq.Integer", "tq.Unit"));
    assert_eq!(edit["attempt"]["modules"], json!(["a"]));
    assert!(!edit["errors"].as_array().unwrap().is_empty(), "{edit}");
    let restored = model.save("a.lua", root);
    assert_eq!(restored["attempt"]["modules"], json!(["a"]));
    assert_errors(&restored, &[]);
}

#[test]
fn joins_and_inverse_lookups_by_an_alternative_still_return_the_local_key() {
    let source = r#"
local n, db = tq.namespace("registry"), tq.namespace("store")
tq.use(n)
tq.set_default_namespace(n)
n.Item = tq.dimension{key=tq.String}
local D = n.Item
D:declare("serial", tq.Integer, {inverse = true})
D:declare("label", tq.String)
local codes = D:materialized_as{database="main", table="CODES"}
codes.N = D.serial
codes.C = D.id.key[1]
db.Codes = codes
local labels = D:materialized_as{database="main", table="LABELS"}
labels.N = D.serial
labels.L = D.label
db.Labels = labels
D:require_storage{from={db.Codes, db.Labels}}
n.Line = tq.dimension{key=tq.Integer}
local L = n.Line
L:declare("item", D | nil)
local lines = L:materialized_as{database="main", table="LINES"}
lines.K = L.id.key[1]
lines.N = L.item.serial
db.Lines = lines
L:require_storage()
local out = L:with_namespace(tq.file_namespace("out"))
out.row = L.id.key[1]
out.item = L.item.id.key[1]
out.identity = L.item.id
out.canonical = L.item.id:eq(D.id.key[1]:inverse("sku-b").id)
out.same = L.item:eq(D.id.key[1]:inverse("sku-b"))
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
