//! A local number is promised unique across two independent roots. Both read
//! the same physical table through their own discriminator, in one snapshot.
use super::*;

const INVENTORY: &str = r#"
local n=tq.namespace("items")
local db=tq.namespace("storage")
tq.use(n)
tq.set_default_namespace(n)
n.Book=tq.dimension{key=tq.Integer}
n.Album=tq.dimension{key=tq.Integer}
local function branch(d, tag)
  d:declare("tag",tq.Integer)
  local t=d:materialized_as{database="fixture",table="INVENTORY"}
  t.N=d.id.key[1]
  t.TAG=d.tag
  t:with_inverse(function(row) return row:filter(row.TAG:eq(tag)) end)
  return t
end
db.books=branch(n.Book,1)
db.albums=branch(n.Album,2)
n.All=tq.one_of{n.Book,n.Album}
local All=n.All
All.number=All.id.key[1]
All.number:guarantee{inverse=true}
All.category=All:case{{All:is(n.Book),"book"},{All:is(n.Album),"album"}}
n.Line=tq.dimension{key=tq.Integer}
local L=n.Line
L:declare("target",All | nil)
local t=L:materialized_as{database="fixture",table="LINES"}
t.K=L.id.key[1]
t.N=L.target.number
db.lines=t
L:require_storage()
local out=L:with_namespace(tq.file_namespace("out"))
out.k=L.id.key[1]
out.category=L.target.category
return out
"#;

fn inventory() -> Value {
    json!([
        {"database":"fixture","name":"INVENTORY","fields":[{"name":"N","kind":"integer"},{"name":"TAG","kind":"integer"}],
         "rows":[{"N":41,"TAG":1},{"N":42,"TAG":2},{"N":41,"TAG":9}]},
        {"database":"fixture","name":"LINES","fields":[{"name":"K","kind":"integer"},{"name":"N","kind":"integer"}],
         "rows":[{"K":1,"N":41},{"K":2,"N":42},{"K":3,"N":43},{"K":4},{"K":5,"N":41}]}
    ])
}

fn command(model: &Model, args: &[&str]) -> String {
    let output = model.command(args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn violation_query(model: &Model) -> String {
    let checks: Vec<Value> = serde_json::from_str(&command(model, &["data-tests"])).unwrap();
    let check = checks
        .iter()
        .find(|c| c["subject"] == "items.number" && c["check"] == "unique")
        .unwrap_or_else(|| panic!("{checks:?}"));
    assert_eq!(check["outcome"], "query", "{check}");
    check["sql"].as_str().unwrap().into()
}

fn batch_input(model: &Model) -> String {
    let manifest: Value = serde_json::from_str(&command(
        model,
        &["data-tests", "--batch", "--scope", "scope.json"],
    ))
    .unwrap();
    let check = manifest["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| {
            c["kind"] == "unique" && c["guarantee"].as_str().unwrap().contains("items.number")
        })
        .unwrap();
    assert!(check["evidence"]["sql"].is_string(), "{check}");
    let id = format!("derived-{}", check["id"].as_str().unwrap());
    let job = manifest["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["id"] == id)
        .unwrap();
    let inputs = job["inputs"].as_object().unwrap();
    assert_eq!(inputs.len(), 1, "{job}");
    inputs["fixture.INVENTORY"].as_str().unwrap().into()
}

#[test]
fn shared_local_number_recovers_one_optional_reference_without_read_time_validation() {
    let model = Model::new(&[("model.lua", INVENTORY)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = command(&model, &["sql", "model.lua"]);
    assert!(
        !sql.contains("COUNT(") && !sql.contains("GROUP BY"),
        "{sql}"
    );
    execute(
        &sql,
        inventory(),
        json!([
            {"k":1,"category":"book"},{"k":2,"category":"album"},
            {"k":3,"category":null},{"k":4,"category":null},{"k":5,"category":"book"}
        ]),
    );
}

#[test]
fn check_compares_local_numbers_between_two_filters_of_one_table() {
    let model = Model::new(&[("model.lua", INVENTORY)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = violation_query(&model);
    execute(&sql, inventory(), json!([]));
    let mut broken = inventory();
    broken[0]["rows"]
        .as_array_mut()
        .unwrap()
        .push(json!({"N":41,"TAG":2}));
    execute(
        &sql,
        broken,
        json!([
            {"missing":false,"occurrences":2}
        ]),
    );
    fs::write(
        model.0.join("scope.json"),
        r#"{"connection":"fixture","role":"reader","policy":"test-isolated"}"#,
    )
    .unwrap();
    let original = batch_input(&model);
    for changed in [
        INVENTORY.replace("n.Book,1", "n.Book,3"),
        INVENTORY.replace("n.Album,2", "n.Album,4"),
    ] {
        assert_errors(&model.save("model.lua", &changed), &[]);
        assert_ne!(batch_input(&model), original);
    }
}

#[test]
fn a_common_number_cannot_hide_a_text_key() {
    let mixed = INVENTORY.replace(
        "n.Album=tq.dimension{key=tq.Integer}",
        "n.Album=tq.dimension{key=tq.String}",
    );
    let model = Model::new(&[("model.lua", &mixed)]);
    let errors = model.rebuild();
    assert!(
        messages(&errors["errors"]).any(|s| s.contains("one type")),
        "{errors}"
    );
}

#[test]
fn the_two_branches_do_not_prove_a_common_inverse() {
    let source = INVENTORY.split_once("All.number:guarantee").unwrap().0;
    let unchecked = format!("{source}\nAll.test=All.number:inverse(All.number)");
    let model = Model::new(&[("model.lua", &unchecked)]);
    let errors = model.rebuild();
    assert!(
        messages(&errors["errors"]).any(|s| s.contains("not invertible")),
        "{errors}"
    );
}

#[test]
fn an_unfiltered_alias_does_not_supply_independent_evidence() {
    let aliased = INVENTORY.replace(
        "t:with_inverse(function(row) return row:filter(row.TAG:eq(tag)) end)",
        "if tag==1 then t:with_inverse(function(row) return row:filter(row.TAG:eq(tag)) end) end",
    );
    let model = Model::new(&[("model.lua", &aliased)]);
    assert_errors(&model.rebuild(), &[]);
    let checks: Vec<Value> = serde_json::from_str(&command(&model, &["data-tests"])).unwrap();
    let check = checks
        .iter()
        .find(|c| c["subject"] == "items.number" && c["check"] == "unique")
        .unwrap_or_else(|| panic!("{checks:?}"));
    assert_eq!(check["outcome"], "no_evidence", "{check}");
}

fn direct_union() -> String {
    let (before, branches) = INVENTORY.split_once("local function branch").unwrap();
    let (_, union) = branches.split_once("n.All=").unwrap();
    format!("{before}n.All={union}").replace(
        "n.Line=tq.dimension",
        r#"
local inv=All:materialized_as{database="fixture",table="INVENTORY"}
inv.N=All.number
inv.TAG=All.category
db.Inventory=inv
All:require_storage()
n.Line=tq.dimension"#,
    )
}

#[test]
fn one_binding_of_the_whole_union_is_a_provider_of_its_guaranteed_key() {
    let source = direct_union().replace(
        "return out",
        r#"
out.number=L.target.number
out.book=L.target:is(n.Book)
out.nominal=L.target.id.type
return out"#,
    );
    let model = Model::new(&[("model.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = command(&model, &["sql", "model.lua"]);
    let mut tables = inventory();
    tables[0]["fields"][1]["kind"] = json!("string");
    tables[0]["rows"] = json!([{"N":41,"TAG":"book"},{"N":42,"TAG":"album"}]);
    let book = r#"{"@base":["items","Book"]}"#;
    let album = r#"{"@base":["items","Album"]}"#;
    execute(
        &sql,
        tables,
        json!([
            {"k":1,"category":"book","number":41,"book":true,"nominal":book},
            {"k":2,"category":"album","number":42,"book":false,"nominal":album},
            {"k":3,"category":null,"number":null,"book":false,"nominal":"Null"},
            {"k":4,"category":null,"number":null,"book":false,"nominal":"Null"},
            {"k":5,"category":"book","number":41,"book":true,"nominal":book}
        ]),
    );
    assert_eq!(sql.matches(" JOIN ").count(), 1, "{sql}");
}

#[test]
fn the_number_alone_supports_a_lookup_but_cannot_supply_a_nominal_tag() {
    let source = direct_union().replace("inv.TAG=All.category", "").replace(
        "out.category=L.target.category",
        "out.number=L.target.number",
    );
    let model = Model::new(&[("model.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = command(&model, &["sql", "model.lua"]);
    let mut tables = inventory();
    tables[0]["fields"].as_array_mut().unwrap().truncate(1);
    tables[0]["rows"] = json!([{"N":41},{"N":42}]);
    execute(
        &sql,
        tables,
        json!([
            {"k":1,"number":41},{"k":2,"number":42},{"k":3,"number":null},
            {"k":4,"number":null},{"k":5,"number":41}
        ]),
    );
    assert_eq!(sql.matches(" JOIN ").count(), 1, "{sql}");
    assert!(
        !sql.contains("GROUP BY") && !sql.contains("DISTINCT"),
        "{sql}"
    );
    let typed = source.replace("out.number=L.target.number", "out.nominal=L.target.id.type");
    assert_errors(&model.save("model.lua", &typed), &[]);
    let output = model.command(&["sql", "model.lua"]);
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && diagnostic.contains("branch discriminator"),
        "{diagnostic}"
    );
}

#[test]
fn the_single_union_table_checks_nulls_and_duplicates_across_all_kinds() {
    let source = direct_union();
    let model = Model::new(&[("model.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    let checks: Vec<Value> = serde_json::from_str(&command(&model, &["data-tests"])).unwrap();
    let test = |kind: &str| {
        checks
            .iter()
            .find(|c| {
                c["check"] == kind && c["sql"].as_str().is_some_and(|s| s.contains("INVENTORY"))
            })
            .and_then(|c| c["sql"].as_str())
            .unwrap_or_else(|| panic!("{checks:?}"))
    };
    let mut tables = inventory();
    tables[0]["fields"][1]["kind"] = json!("string");
    tables[0]["rows"] = json!([
        {"N":41,"TAG":"book"}, {"N":41,"TAG":"album"},
        {"N":42,"TAG":"book"}, {"N":null,"TAG":"album"}
    ]);
    execute(test("fact_key"), tables.clone(), json!([{"N":null}]));
    execute(test("row_key"), tables, json!([{"N":41,"ROWS":2}]));
}

#[test]
fn the_common_number_does_not_read_the_tag_and_a_restricted_lookup_keeps_its_condition() {
    let source = direct_union().replace(
        "out.category=L.target.category",
        "out.number=L.target.number",
    );
    let model = Model::new(&[("model.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = command(&model, &["sql", "model.lua"]);
    assert!(!sql.contains("TAG") && !sql.contains("CASE"), "{sql}");
    assert_eq!(sql.matches(" JOIN ").count(), 1, "{sql}");
    let mut tables = inventory();
    tables[0]["fields"][1]["kind"] = json!("string");
    tables[0]["rows"] = json!([{"N":41,"TAG":"book"},{"N":42,"TAG":"album"}]);
    execute(
        &sql,
        tables.clone(),
        json!([
            {"k":1,"number":41},{"k":2,"number":42},{"k":3,"number":null},
            {"k":4,"number":null},{"k":5,"number":41}
        ]),
    );
    let restricted = source.replace(
        "L.target.number\nreturn out",
        "L:case{{L.id.key[1]:eq(1),L.target}}.number\nreturn out",
    );
    assert_ne!(source, restricted);
    assert_errors(&model.save("model.lua", &restricted), &[]);
    let sql = command(&model, &["sql", "model.lua"]);
    execute(
        &sql,
        tables,
        json!([
            {"k":1,"number":41},{"k":2,"number":null},{"k":3,"number":null},
            {"k":4,"number":null},{"k":5,"number":null}
        ]),
    );
}
