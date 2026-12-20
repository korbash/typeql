//! Typed system identity is independent of metric lookup and display.
use super::*;

const FIXTURE: &str = r#"
local n,db=tq.namespace("items"),tq.namespace("store")
tq.use(n)
tq.set_default_namespace(n)
n.Item=tq.dimension()
local D=n.Item
D:declare("id",tq.Integer,{inverse=true})
D:declare("value",tq.String|nil)
D._value=D.id:literal("same label")
local c=tq.catalog{schema=D,rows={{K=1,V="1"},{K=2},{K=3}}}
c.K=D.id
c.V=D.value
db.Items=c
local output=tq.file_namespace("out")
local out=D:with_namespace(output)
"#;

fn rows(body: &str, expected: Value) -> String {
    let source = format!("{FIXTURE}{body}");
    let path = "demo/model.lua";
    let model = Model::new(&[(path, &source)]);
    assert_errors(&model.rebuild(), &[]);
    let query = model.command(&["sql", path]);
    assert!(
        query.status.success(),
        "{}",
        String::from_utf8_lossy(&query.stderr)
    );
    let sql = String::from_utf8(query.stdout).unwrap();
    assert_eq!(
        sql_execution::check(
            &json!({"tables": [], "queries": [{"name": "system ID", "sql": sql,
                "parameters": [], "expected": expected}]}),
            false
        ),
        1,
        "{sql}"
    );
    sql
}

#[test]
fn the_system_id_and_user_id_coexist_and_round_trip_without_a_lookup() {
    let sql = rows(
        r#"
out.data=D.id
out.fact=D:id()
out.number=D.id:id()
out.back=D:id():inverse(D:id()).id
out.same=D:id():eq(out:id())
return out
"#,
        json!([
        {"data":1, "fact":r#"{"type":{"@base":["items","Item"]},"key":[1]}"#, "number":r#"{"type":"Number","key":[1]}"#, "back":1,"same":true},
        {"data":2, "fact":r#"{"type":{"@base":["items","Item"]},"key":[2]}"#, "number":r#"{"type":"Number","key":[2]}"#, "back":2,"same":true},
        {"data":3, "fact":r#"{"type":{"@base":["items","Item"]},"key":[3]}"#, "number":r#"{"type":"Number","key":[3]}"#, "back":3,"same":true}
        ]),
    );
    assert!(!sql.contains(" JOIN "), "{sql}");
}

#[test]
fn null_has_an_id_and_a_group_of_its_own() {
    rows(
        r#"
local key=D.value:id()
local G=key:image{"identity"}
G.n=D:count{by=key}
return G
"#,
        json!([
        {"identity":r#"{"type":"String","key":["1"]}"#,"n":1},
        {"identity":r#"{"type":"Null","key":[]}"#,"n":2}
        ]),
    );
}

#[test]
fn structure_belongs_to_the_type_and_only_primitive_leaves_to_the_key() {
    rows(
        r#"
local missing=D.value:literal(nil)
local a=tq.tuple{b=missing,a=tq.tuple(D.id,tq.unit)}
local b=tq.tuple{a=tq.tuple(D.id,tq.unit),b=missing}
out.fact=a:id()
out.same=a:id():eq(b:id())
out.different=tq.tuple{a=missing}:id():ne(missing:id())
out.mixed=D.id:id():eq(D.value:id())
return out
"#,
        json!([
        {"fact":r#"{"type":{"a":["Number","Unit"],"b":"Null"},"key":[1]}"#,"same":true,"different":true,"mixed":false},
        {"fact":r#"{"type":{"a":["Number","Unit"],"b":"Null"},"key":[2]}"#,"same":true,"different":true,"mixed":false},
        {"fact":r#"{"type":{"a":["Number","Unit"],"b":"Null"},"key":[3]}"#,"same":true,"different":true,"mixed":false}
        ]),
    );
}

#[test]
fn id_composition_does_not_make_an_ordinary_nonunique_metric_injective() {
    for (body, expected) in [
        (
            "out.bad=D.value:id():inverse(D.value:id())",
            "not invertible",
        ),
        ("out.bad=D:id(1)", "no arguments"),
        (r#"out.bad=D.value:id()["@id"]"#, "system ID is opaque"),
        (
            r#"out.bad=tq.tuple{ref=D:id()}.ref["@id"]"#,
            "system ID is opaque",
        ),
    ] {
        let source = format!("{FIXTURE}{body}");
        let model = Model::new(&[("model.lua", &source)]);
        let report = model.rebuild();
        assert!(
            messages(&report["errors"]).any(|s| s.contains(expected)),
            "{}",
            report["errors"]
        );
    }
}

#[test]
fn the_image_of_a_union_inverts_on_its_own_typed_facts() {
    rows(
        r#"
n.Other=tq.dimension()
local E=n.Other
E:declare("serial",tq.Integer,{inverse=true})
local t=tq.catalog{schema=E,rows={{S=1}}}
t.S=E.serial
db.Others=t
n.All=tq.one_of{D,E}
local A=n.All
local ids=A:id():image{"identity"}
local restored=A:id():inverse(ids.identity)
ids.first=restored:is(D)
return ids
"#,
        json!([
        {"identity":r#"{"type":{"@base":["items","Item"]},"key":[1]}"#,"first":true},
        {"identity":r#"{"type":{"@base":["items","Item"]},"key":[2]}"#,"first":true},
        {"identity":r#"{"type":{"@base":["items","Item"]},"key":[3]}"#,"first":true},
        {"identity":r#"{"type":{"@base":["items","Other"]},"key":[1]}"#,"first":false}
        ]),
    );
}

#[test]
fn the_unaliased_id_image_displays_the_whole_value() {
    rows(
        r#"
return D.value:id():image()
"#,
        json!([
        {"_value":r#"{"type":"String","key":["1"]}"#},
        {"_value":r#"{"type":"Null","key":[]}"#}
        ]),
    );
}

#[test]
fn an_id_does_not_change_with_a_value_refinement_or_a_missing_property() {
    rows(
        r#"
local number=D.id:as_type(tq.Number)
out.same=D.id:id():eq(number:id())
out.missing=D.value:is()
out.has=D.value:id():is_not()
out.f=D.id:eq(0):id()
return out
"#,
        json!([
        {"same":true, "missing":false, "has":true, "f":r#"{"type":"Bool","key":[false]}"#},
        {"same":true, "missing":true, "has":true, "f":r#"{"type":"Bool","key":[false]}"#},
        {"same":true, "missing":true, "has":true, "f":r#"{"type":"Bool","key":[false]}"#}
        ]),
    );
}

#[test]
fn a_missing_reference_has_a_present_id_and_no_inverse_match() {
    rows(
        r#"
local r=D.id:inverse(D.id+1)
out.ptr=r:id()
out.back=D:id():inverse(r:id()).id
out.missing=r:is()
out.absent=r:id():is()
return out
"#,
        json!([{"ptr":r#"{"type":{"@base":["items","Item"]},"key":[2]}"#,"back":2,"missing":false,"absent":false},{"ptr":r#"{"type":{"@base":["items","Item"]},"key":[3]}"#,"back":3,"missing":false,"absent":false},{"ptr":r#"{"type":"Null","key":[]}"#,"back":null,"missing":true,"absent":false}]),
    );
}

#[test]
fn id_union_image_has_a_whole_value_projection() {
    rows(
        r#"
return D.id:eq(1):choose(D.id:id(),D.value:id()):image()
"#,
        json!([{"_value":r#"{"type":"Number","key":[1]}"#},{"_value":r#"{"type":"Null","key":[]}"#}]),
    );
}

#[test]
fn flat_base_keys_keep_their_primitive_positions_even_with_repeated_types() {
    rows(
        r#"
n.Pair=tq.dimension()
local P=n.Pair
P:declare("pair",tq.product{x=tq.Integer,y=tq.Integer},{key=true})
local t=tq.catalog{schema=P,rows={{X=1,Y=2},{X=2,Y=1}}}
t.X=P.pair.x
t.Y=P.pair.y
db.Pairs=t
local facts=P:with_namespace(output)
facts.fact=P:id()
return facts
"#,
        json!([{"fact":r#"{"type":{"@base":["items","Pair"]},"key":[1,2]}"#},{"fact":r#"{"type":{"@base":["items","Pair"]},"key":[2,1]}"#}]),
    );
}

#[test]
fn a_nullable_alternate_key_is_not_flattened_as_a_local_key() {
    let source = r#"local n,db=tq.namespace("items"),tq.namespace("store")
tq.use(n)
tq.set_default_namespace(n)
n.Item=tq.dimension()
local D=n.Item
D:declare("pair",tq.product{x=tq.Integer|nil,y=tq.Integer|nil},{inverse=true})
local t=tq.catalog{schema=D,rows={{X=1},{Y=1}}}
t.X=D.pair.x
t.Y=D.pair.y
db.Items=t
local out=D:with_namespace(tq.file_namespace("out"))
out.fact=D:id()
return out"#;
    let path = "demo/model.lua";
    let model = Model::new(&[(path, source)]);
    // The alternate inverse is valid. Only projecting it as a flat
    // local key fails, during query planning rather than declaration.
    assert_errors(&model.rebuild(), &[]);
    let check = model.command(&["check"]);
    assert!(!check.status.success());
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    let expected = "key = true requires one non-null primitive base per position in a flat key; x has type Integer | Null in display column fact (demo/model.lua:12)";
    assert_errors(&report, &[expected]);
    let query = model.command(&["sql", path]);
    assert!(!query.status.success());
    assert_eq!(
        String::from_utf8_lossy(&query.stderr).trim(),
        format!("typeql-lsp: {expected}")
    );
}

#[test]
fn the_same_key_shape_does_not_prove_membership_in_a_filtered_id_image() {
    rows(
        r#"
local S=D:filter(D.id:lt(3))
out.serial=D.id
out.visible=S:id():inverse(D:id()).id
out.restored=D.id:id():inverse(D.id:id()).id
return out
"#,
        json!([
            {"serial":1,"visible":1,"restored":1},
            {"serial":2,"visible":2,"restored":2},
            {"serial":3,"visible":null,"restored":3}
        ]),
    );
}
