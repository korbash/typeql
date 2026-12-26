//! Each lookup part has its own scalar carrier. Neither matching on a
//! converted spelling nor retaining an incompatible JOIN is sound.
use super::*;

const FIXED_TAGS: &str = r#"log:case{{log:is(map.Scans),"word"},{log:is(map.Ticks),"serial"}}"#;

const ASSETS: &str = r#"
local map = tq.namespace("registry")
local db = tq.namespace("bindings")
local word = tq.product{family=tq.value(tq.String, "word"), token=tq.String}
-- This third catalog shares the text carrier. Only the tag rules it out.
local alias = tq.product{family=tq.value(tq.String, "alias"), token=tq.String}
local serial = tq.product{family=tq.value(tq.String, "serial"), token=tq.Integer}
map.Asset = tq.dimension{key=tq.Integer}
local asset = map.Asset:with_namespace(map)
asset:declare("key", word | alias, {inverse=true})
map.Meter = tq.dimension{key=tq.Integer}
local meter = map.Meter:with_namespace(map)
meter:declare("key", serial, {inverse=true})
local function supply(name, kind)
    local portion = map.Asset:filter(asset.key:is(kind))
    local storage = portion:materialized_as{database="lab",table=name,key={"TOKEN"}}
    storage.K = portion.id.key[1]
    storage.TOKEN = portion:with_namespace(map).key.token
    db[name] = storage
end
supply("WORDS", word)
local readings = map.Meter:materialized_as{database="lab",table="SERIALS",key={"TOKEN"}}
readings.K = meter.id.key[1]
readings.TOKEN = meter.key.token
db.SERIALS = readings
supply("ALIASES", alias)
local function feed(name, kind)
    map[name] = tq.dimension{key=tq.Integer}
    local ref = map[name]:with_namespace(map)
    ref.index = ref.id.key[1]
    ref:declare("token", kind)
    local storage = map[name]:materialized_as{database="lab",table=name}
    storage.ORD = ref.id.key[1]
    storage.PAYLOAD = ref.token
    db[name] = storage
    return ref
end
local w = feed("Scans", tq.String)
local s = feed("Ticks", tq.Integer)
"#;

const QUERY: &str = r#"
map.Log = tq.one_of{map.Scans,map.Ticks}
local log = map.Log
local id = log:case{{log:is(map.Scans),w.token},{log:is(map.Ticks),s.token}}
local family = FAMILY
local probe = log:case{{id:is_not(),tq.tuple{family=family,token=id}}}
local found = log:case{
    {id:is(tq.String), asset.key:inverse(probe):with_namespace(map).key},
    {id:is(tq.Integer), meter.key:inverse(probe):with_namespace(map).key},
}
local out = log:with_namespace(tq.file_namespace())
local k = found.token
out.family = found.family
out.code = OUTPUT
return out
"#;

fn check_links(tags: &str, output: &str) {
    let query = QUERY.replace("FAMILY", tags).replace("OUTPUT", output);
    check_report(
        &query,
        json!([
            {"family":"word","code":"blue"},{"family":"word","code":"37"},
            {"family":"word","code":"009"},{"family":null,"code":null},
            {"family":"serial","code":"37"},{"family":"serial","code":"9"},
            {"family":null,"code":null}
        ]),
    );
}

fn check_report(query: &str, expected: Value) {
    let source = format!("{ASSETS}{query}");
    let model = Model::new(&[("report.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    let query = aggregate_sql(&model, "report.lua");
    let sql = query["sql"].as_str().unwrap();
    // SQLite can silently coerce keys that Snowflake would reject.
    // Check the joins as well as running the generated query.
    let profile = sql_execution::profile(sql);
    assert_eq!(profile.occurrences("join:left"), 2, "{sql}");
    let sources = json!([
        {"database":"lab","name":"WORDS","fields":[{"name":"K","kind":"integer"},{"name":"TOKEN","kind":"string"}],
         "rows":[{"K":1,"TOKEN":"blue"},{"K":2,"TOKEN":"37"},{"K":3,"TOKEN":"009"},{"K":4,"TOKEN":"41"}]},
        {"database":"lab","name":"SERIALS","fields":[{"name":"K","kind":"integer"},{"name":"TOKEN","kind":"integer"}],
         "rows":[{"K":5,"TOKEN":37},{"K":6,"TOKEN":9},{"K":7,"TOKEN":99}]},
        {"database":"lab","name":"Scans","fields":[{"name":"ORD","kind":"integer"},{"name":"PAYLOAD","kind":"string"}],
         "rows":[{"ORD":1,"PAYLOAD":"blue"},{"ORD":2,"PAYLOAD":"37"},{"ORD":3,"PAYLOAD":"009"},{"ORD":4,"PAYLOAD":"99"}]},
        {"database":"lab","name":"Ticks","fields":[{"name":"ORD","kind":"integer"},{"name":"PAYLOAD","kind":"integer"}],
         "rows":[{"ORD":1,"PAYLOAD":37},{"ORD":2,"PAYLOAD":9},{"ORD":3,"PAYLOAD":41}]}
    ]);
    assert_eq!(
        sql_execution::check(
            &json!({
                "tables":sources,
                "queries":[{"name":"tagged inverse","sql":sql,"parameters":query["parameters"],
                    "expected":expected}]
            }),
            false
        ),
        1,
        "{sql}"
    );
}

#[test]
fn matching_a_tagged_inverse_skips_incompatible_catalogs_before_comparison() {
    check_links(
        FIXED_TAGS,
        r#"log:case{{k:is(tq.Integer),k:as_type(tq.Integer):to_string()},{k:is(tq.String),k:as_type(tq.String)}}"#,
    );
}

#[test]
fn rendering_a_mixed_inverse_key_converts_each_selected_scalar() {
    check_links(FIXED_TAGS, "k:to_string()");
}

#[test]
fn a_dynamic_tag_cannot_turn_a_number_into_a_text_key_or_vice_versa() {
    // The last row of each feed names the other catalog. Its spelling
    // exists there, but with a different scalar type.
    check_links(
        r#"log:case{{w.index:eq(4),"serial"},{s.index:eq(3),"word"},{log:is(map.Scans),"word"},{log:is(map.Ticks),"serial"}}"#,
        "k:to_string()",
    );
}

#[test]
fn literal_tag_of_an_optional_lookup_uses_the_present_rows_carrier() {
    // The first lookup can miss. Even when it succeeds, the second
    // lookup need not find the token under the requested tag.
    check_report(
        r#"
w.asset = asset.key:inverse(tq.tuple{family="word",token=w.token})
local record = w.index:inverse(s.index * 2):with_namespace(map)
local found = record.asset:with_namespace(map).key
local out = map.Ticks:with_namespace(tq.file_namespace())
out.position = s.index
out.family = found.family
out.code = found.token:to_string()
return out
"#,
        json!([
            {"position":1,"family":"word","code":"37"},
            {"position":2,"family":null,"code":null},
            {"position":3,"family":null,"code":null}
        ]),
    );
}
