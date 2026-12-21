//! Typed system identity is independent of metric lookup and display.
use super::*;

const FIXTURE: &str = r#"
local n,db=tq.namespace("items"),tq.namespace("store")
tq.use(n)
tq.set_default_namespace(n)
n.Item=tq.dimension{key=tq.Integer}
local D=n.Item
D:declare("value",tq.String|nil)
local c=tq.catalog{schema=D,rows={{K=1,V="1"},{K=2},{K=3}}}
c.K=D.id.key[1]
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
fn the_system_id_and_its_key_component_coexist_and_round_trip_without_a_lookup() {
    let sql = rows(
        r#"
out.data=D.id.key[1]
out.fact=D.id
out.number=D.id.key[1].id
out.back=D.id:inverse(D.id).id.key[1]
out.same=D.id:eq(out.id)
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
local key=D.value.id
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
local a=tq.tuple{b=missing,a=tq.tuple(D.id.key[1],tq.unit)}
local b=tq.tuple{a=tq.tuple(D.id.key[1],tq.unit),b=missing}
out.fact=a.id
out.same=a.id:eq(b.id)
out.different=tq.tuple{a=missing}.id:ne(missing.id)
out.mixed=D.id.key[1].id:eq(D.value.id)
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
        ("out.bad=D.value.id:inverse(D.value.id)", "not invertible"),
        ("out.bad=D:id(1)", "id"),
        (r#"out.bad=D.value.id["@id"]"#, "system ID is opaque"),
        (
            r#"out.bad=tq.tuple{ref=D.id}.ref["@id"]"#,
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
n.Other=tq.dimension{key=tq.Integer}
local E=n.Other

local t=tq.catalog{schema=E,rows={{S=1}}}
t.S=E.id.key[1]
db.Others=t
n.All=tq.one_of{D,E}
local A=n.All
local ids=A.id:image{"identity"}
local restored=A.id:inverse(ids.identity)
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
fn a_report_without_visible_metrics_returns_the_full_id() {
    rows(
        "return out",
        json!([
            {"id":r#"{"type":{"@base":["items","Item"]},"key":[1]}"#},
            {"id":r#"{"type":{"@base":["items","Item"]},"key":[2]}"#},
            {"id":r#"{"type":{"@base":["items","Item"]},"key":[3]}"#}
        ]),
    );
}

#[test]
fn report_examples_select_names_numbers_and_references_independently() {
    let guide = include_str!("../../../docs/dimensions-and-images.md");
    let example = |heading: &str| {
        let (_, section) = guide.split_once(heading).unwrap();
        let (_, code) = section.split_once("```lua\n").unwrap();
        code.split_once("\n```").unwrap().0
    };
    let definitions = r#"
local shop=tq.namespace("shop")
shop.User=tq.dimension{key=tq.Integer}
local user=shop.User:with_namespace(shop)
user:declare("name",tq.String)
user:declare("email",tq.String|nil)
local t=tq.catalog{schema=shop.User,rows={{K=42,N="same",E="A@Example.org"},{K=7,N="same"}}}
t.K=user.id.key[1]
t.N=user.name
t.E=user.email
shop.Users=t
shop.Order=tq.dimension{key=tq.Integer}
local order=shop.Order:with_namespace(shop)
order:declare("buyer",shop.User|nil)
local o=tq.catalog{schema=shop.Order,rows={{K=1,U=42},{K=2,U=7},{K=3}}}
o.K=order.id.key[1]
o.U=order.buyer.id.key[1]
shop.Orders=o
"#;
    let first = r#"{"type":{"@base":["shop","User"]},"key":[42]}"#;
    let second = r#"{"type":{"@base":["shop","User"]},"key":[7]}"#;
    rows(
        &format!("{definitions}{}", example("## ID и подпись в отчёте")),
        json!([
            {"identity":first,"name":"same","number":42},
            {"identity":second,"name":"same","number":7}
        ]),
    );
    rows(
        &format!("{definitions}{}", example("### Ссылка на покупателя")),
        json!([
            {"buyer":first,"email":"a@example.org","number":42},
            {"buyer":second,"email":null,"number":7},
            {"buyer":null,"email":null,"number":null}
        ]),
    );
}

#[test]
fn the_unaliased_id_image_displays_the_whole_value() {
    rows(
        r#"
return D.value.id:image()
"#,
        json!([
        {"id":r#"{"type":"String","key":["1"]}"#},
        {"id":r#"{"type":"Null","key":[]}"#}
        ]),
    );
}

#[test]
fn an_id_does_not_change_with_a_value_refinement_or_a_missing_property() {
    rows(
        r#"
local number=D.id.key[1]:as_type(tq.Number)
out.same=D.id.key[1].id:eq(number.id)
out.missing=D.value:is()
out.has=D.value.id:is_not()
out.f=D.id.key[1]:eq(0).id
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
local r=D.id.key[1]:inverse(D.id.key[1]+1)
out.link=r
out.ptr=r.id
out.back=D.id:inverse(r.id).id.key[1]
out.missing=r:is()
out.absent=r.id:is()
return out
"#,
        json!([{"link":r#"{"type":{"@base":["items","Item"]},"key":[2]}"#,"ptr":r#"{"type":{"@base":["items","Item"]},"key":[2]}"#,"back":2,"missing":false,"absent":false},{"link":r#"{"type":{"@base":["items","Item"]},"key":[3]}"#,"ptr":r#"{"type":{"@base":["items","Item"]},"key":[3]}"#,"back":3,"missing":false,"absent":false},{"link":null,"ptr":r#"{"type":"Null","key":[]}"#,"back":null,"missing":true,"absent":false}]),
    );
}

#[test]
fn id_union_image_has_a_whole_value_projection() {
    rows(
        r#"
return D.id.key[1]:eq(1):choose(D.id.key[1].id,D.value.id):image()
"#,
        json!([{"id":r#"{"type":"Number","key":[1]}"#},{"id":r#"{"type":"Null","key":[]}"#}]),
    );
}

#[test]
fn flat_base_keys_keep_their_primitive_positions_even_with_repeated_types() {
    rows(
        r#"
n.Pair=tq.dimension{key=tq.product{x=tq.Integer,y=tq.Integer}}
local P=n.Pair
local t=tq.catalog{schema=P,rows={{X=1,Y=2},{X=2,Y=1}}}
t.X=P.id.key.x
t.Y=P.id.key.y
db.Pairs=t
local facts=P:with_namespace(output)
facts.fact=P.id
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
n.Item=tq.dimension{key=tq.Integer}
local D=n.Item
D:declare("pair",tq.product{x=tq.Integer|nil,y=tq.Integer|nil},{inverse=true})
local t=tq.catalog{schema=D,rows={{X=1},{Y=1}}}
t.X=D.pair.x
t.Y=D.pair.y
db.Items=t
local out=D:with_namespace(tq.file_namespace("out"))
out.fact=D.id
return out"#;
    let path = "demo/model.lua";
    let model = Model::new(&[(path, source)]);
    // An alternative key cannot supply the system key implicitly.
    let report = model.rebuild();
    let query = model.command(&["sql", path]);
    assert!(!query.status.success(), "{report}");
    assert!(
        String::from_utf8_lossy(&query.stderr).contains("key")
            || String::from_utf8_lossy(&query.stderr).contains("identity"),
        "{query:?}"
    );
}

#[test]
fn the_same_key_shape_does_not_prove_membership_in_a_filtered_id_image() {
    rows(
        r#"
local S=D:filter(D.id.key[1]:lt(3))
out.serial=D.id.key[1]
out.visible=S.id:inverse(D.id).id.key[1]
out.restored=D.id.key[1].id:inverse(D.id.key[1].id).id.key[1]
return out
"#,
        json!([
            {"serial":1,"visible":1,"restored":1},
            {"serial":2,"visible":2,"restored":2},
            {"serial":3,"visible":null,"restored":3}
        ]),
    );
}

#[test]
fn public_key_projections_use_empty_and_singleton_tuples_and_unquoted_type_names() {
    rows(
        r#"
out.tag=D.value.id.type
out.key=D.value.id.key
out.value_at_one=D.value.id.key[1]
out.valid=D.value.id.type:eq("String")
out.k=D.id.key
out.nominal=D.id.type
return out
"#,
        json!([
        {"tag":"String","key":r#"["1"]"#,"value_at_one":"1","valid":true,"k":"[1]","nominal":r#"{"@base":["items","Item"]}"#},
        {"tag":"Null","key":"[]","value_at_one":null,"valid":false,"k":"[2]","nominal":r#"{"@base":["items","Item"]}"#},
        {"tag":"Null","key":"[]","value_at_one":null,"valid":false,"k":"[3]","nominal":r#"{"@base":["items","Item"]}"#}
           ]),
    );
}

#[test]
fn structural_id_key_omits_absent_leaves_before_numbering_the_remaining_positions() {
    rows(
        r#"
local key=tq.tuple(D.value:is():choose(nil,D.id.key[1]), D.id.key[1]+4).id.key
out.k=key
out.a=key[1]
out.b=key[2]
return out
"#,
        json!([
        {"a":1,"b":5,"k":"[1,5]"},
        {"a":6,"b":null,"k":"[6]"},
        {"a":7,"b":null,"k":"[7]"}
           ]),
    );
}

#[test]
fn changing_a_root_schema_does_not_reinterpret_position_one_as_the_entire_key() {
    let source = r#"local n=tq.namespace("items")
n.Item=tq.dimension{key=tq.Integer}"#;
    let reader = r#"local n=tq.namespace("items")
local out=n.Item:with_namespace(tq.file_namespace("out"))
out.k=n.Item.id.key[1]
return out"#;
    let model = Model::new(&[("a.lua", source), ("b.lua", reader)]);
    assert_errors(&model.rebuild(), &[]);
    let replacement = source.replace("tq.Integer", "tq.product{shop=tq.String,seq=tq.Integer}");
    let changed = model.save("a.lua", &replacement);
    let cold = Model::new(&[("a.lua", &replacement), ("b.lua", reader)]).rebuild();
    assert!(
        !changed["errors"].as_array().unwrap().is_empty(),
        "{changed}"
    );
    assert_eq!(
        messages(&changed["errors"]).collect::<Vec<_>>(),
        messages(&cold["errors"]).collect::<Vec<_>>()
    );
    assert_errors(&model.save("a.lua", source), &[]);
}

#[test]
fn a_zero_length_key_does_not_contribute_a_unit_in_position_one_of_a_union() {
    let source = r#"
local n=tq.namespace("items")
n.Single=tq.dimension{key=tq.Unit}
n.Many=tq.dimension{key=tq.Integer}
n.All=tq.one_of{n.Single,n.Many}
local out=n.All:with_namespace(n)
out.identity=n.All.id
"#;
    let model = Model::new(&[("model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let report = model.save("model.lua", &format!("{source}\nout.k=n.All.id.key[1]"));
    assert!(
        messages(&report["errors"]).any(|e| e.contains("common flat layout")),
        "{report}"
    );
}

#[test]
fn the_empty_key_of_null_is_distinct_from_an_absent_system_identity() {
    rows(
        r#"
local selected = D:case{{D.id.key[1]:lt(3), D.value.id}}
out.k=D.id.key[1]
out.tag=selected.type
out.components=selected.key
return out
"#,
        json!([
            {"k":1,"tag":"String","components":"[\"1\"]"},
            {"k":2,"tag":"Null","components":"[]"},
            {"k":3,"tag":null,"components":null}
        ]),
    );
}

#[test]
fn a_stored_empty_key_produces_an_array_contract_of_length_zero() {
    let source = r#"
local n,db = tq.namespace("example"),tq.namespace("storage")
n.Single = tq.dimension{key=tq.Unit}
local t=n.Single:materialized_as{database="fixture",table="SETTINGS"}
t.K=n.Single.id.key
db.settings=t
"#;
    let model = Model::new(&[("model.lua",source)]);
    assert_errors(&model.rebuild(), &[]);
    fs::write(model.0.join("scope.json"),
        r#"{"connection":"fixture","role":"reader","policy":"test-isolated"}"#).unwrap();
    for args in [vec!["data-tests"], vec!["data-tests","--batch","--scope","scope.json"]] {
        let out=model.command(&args);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let manifest:String=String::from_utf8(out.stdout).unwrap();
        assert!(manifest.contains("ARRAY_SIZE") || manifest.contains("json_array"), "{manifest}");
    }
}
