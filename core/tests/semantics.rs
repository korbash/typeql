use serde_json::{json, Value};
thread_local! { static ENGINE: typeql_core::Engine = typeql_core::Engine::memory().unwrap(); }
fn dispatch(value: Value) -> Result<Value, String> {
    ENGINE
        .with(|engine| engine.request(value))
        .map_err(|error| error.to_string())
}
fn request(value: Value) -> Value {
    dispatch(value).unwrap()
}
fn declaration(kind: &str, parts: Value) -> String {
    let input = serde_json::from_value(json!({"kind":kind,"parts":parts})).unwrap();
    ENGINE.with(|engine| engine.type_node(input)).unwrap()
}
fn nominal(name: &str) -> String {
    declaration("nominal-dimension", json!({"name":name,"module":"test"}))
}
fn builtin(name: &str) -> String {
    declaration("nominal-dimension", json!({"name":name,"builtin":name}))
}
fn sets(method: &str, left: &str, right: Option<&str>, extra: Value) -> Value {
    let mut r = json!({"operation":"sets","method":method,"left":left,"right":right,"null":builtin("Null")});
    for (key, value) in extra.as_object().into_iter().flatten() {
        r[key] = value.clone();
    }
    let v = request(r);
    v.get("value").cloned().unwrap_or(v)
}
fn combined(method: &str, left: &str, right: &str) -> String {
    sets(method, left, Some(right), json!({}))["type"].as_str().unwrap().into()
}
#[test]
fn matrix_keeps_same_name_declarations_and_null_for_inapplicability() {
    let (a, b, null) = (nominal("A"), nominal("B"), builtin("Null"));
    let declarations = json!([
        {"id":1,"name":"value","domain":a,"result":b},
        {"id":2,"name":"value","domain":b,"result":a}
    ]);
    let rows = sets(
        "matrix",
        &a,
        None,
        json!({"declarations":declarations}),
    );
    assert_eq!(rows.as_array().unwrap().len(), 2);
    assert_eq!(rows[0]["id"], 1);
    assert_eq!(rows[0]["result"], b);
    assert_eq!(rows[1]["id"], 2);
    assert_eq!(rows[1]["result"], null);
    assert_eq!(rows[1]["applicable"], false);
}
#[test]
fn hidden_specific_declaration_cannot_shadow_visible_general_declaration() {
    let a = nominal("A");
    let ab = combined("union", &a, &nominal("B"));
    let rows = sets(
        "resolve",
        &a,
        None,
        json!({"name":"value","declarations":[
            {"id":1,"name":"value","domain":ab,"eligible":true,"rank":10},
            {"id":2,"name":"value","domain":a,"eligible":false,"rank":100}
        ]}),
    );
    assert_eq!(rows["candidates"][0]["id"], 1);
    assert_eq!(rows["candidates"].as_array().unwrap().len(), 1);
}
#[test]
fn product_projection_is_access_not_set_inclusion() {
    let a = nominal("A");
    let product = combined("product", &a, &nominal("B"));
    assert_eq!(
        sets("subtype", &product, Some(&a), json!({})),
        false
    );
    let access = sets("accessible", &product, None, json!({}));
    assert_eq!(access[1]["projection"], json!(["left"]));
    assert_eq!(access[1]["type"], a);
}
#[test]
fn lattice_reduces_transitive_edges() {
    let a = nominal("A");
    let ab = combined("union", &a, &nominal("B"));
    let edges = sets(
        "lattice",
        &a,
        None,
        json!({"dimensions":[
            {"id":"a","type":a},{"id":"ab","type":ab},{"id":"any","type":"1"}
        ]}),
    );
    assert_eq!(
        edges,
        json!([{"source":"a","target":"ab"},{"source":"ab","target":"any"}])
    );
}
#[test]
fn sql_compilation_accepts_closed_graph_without_lua() {
    let result = request(json!({"operation":"compile","graph":{
        "version":1,"dialect":"snowflake","plans":[{"id":1,"tag":"values","name":"Anchor","schema":[{"name":"id","kind":"number"}],"rows":[{"id":1}]}],"source":{"tag":"values","id":1},
        "expressions":{"nodes":{"1":{"tag":"literal","kind":"boolean","value":false},"2":{"tag":"literal","kind":"null","value":null}},"next":3},
        "entries":[{"name":"flag","expression":1},{"name":"absent","expression":2}]
    }}));
    let sql = result["sql"].as_str().unwrap();
    assert!(sql.contains("FALSE"));
    assert!(sql.contains("NULL"));
}
#[test]
fn set_refinement_preserves_null_only_when_requested() {
    let a = nominal("A");
    let child = declaration("refinement", json!({"name":"Child","module":"test","parent":a}));
    let result = sets(
        "refine_metrics",
        &a,
        None,
        json!({"metrics":[{"id":1,"shape":"scalar","key":"identity","type":a,"nullable":true}],
            "refinements":[{"target":"identity","type":child,"preserve_null":false}]}),
    );
    assert_eq!(result["1"]["nullable"], json!(false));
    let key = result["1"]["type"].as_str().unwrap();
    assert_eq!(
        sets("equal", key, Some(&child), json!({})),
        json!(true)
    );
}

#[test]
fn literal_identity_normalizes_float_integers_without_rounding_large_integers() {
    let number = builtin("Number");
    let make = |value: Value| sets("literal", &number, None, json!({"value":value}));
    assert_eq!(make(json!(2))["type"], make(json!(2.0))["type"]);
    assert_ne!(
        make(json!(9007199254740992_i64))["type"],
        make(json!(9007199254740993_i64))["type"]
    );
    let value = make(json!(0.1));
    let result = sets(
        "contains_literal",
        value["type"].as_str().unwrap(),
        None,
        json!({"value":0.1,"builtins":{"Number":number,"Null":builtin("Null")}}),
    );
    assert_eq!(result, true);
}
#[test]
fn pullback_transforms_only_the_selected_domain_fields() {
    let result = request(
        json!({"operation":"expressions","method":"pullback","from":1,"parent":3,"projection":{"amount":4},"graph":{
            "version":1,"source":{"tag":"unit"},"plans":[{"id":1,"tag":"model","identity":"id","schema":[]}],
            "expression_roots":[1,2],"expressions":{"nodes":{"1":{"tag":"field","plan":1,"name":"id"},"2":{"tag":"field","plan":1,"name":"amount"},"3":{"tag":"literal","value":7},"4":{"tag":"literal","value":42}},"next":5}
        }}),
    );
    assert_eq!(result["values"], json!([3, 4]));
}
#[test]
fn unary_empty_results_never_reference_an_absent_right_operand() {
    let value = sets("nonnull", &builtin("Null"), None, json!({}));
    assert_eq!(value["type"], "0");
    assert_ne!(value["reference"], "right");
}

#[test]
fn canonical_scalar_results_preserve_null_without_nominal_declarations() {
    let number = builtin("Number");
    let result = sets("scalar_result", &number, None, json!({"add_null":true}));
    assert_eq!(result["type"], number);
    assert_eq!(result["nullable"], json!(true));
    let returns = result["returns"].as_str().unwrap();
    assert_eq!(
        sets("subtype", &builtin("Null"), Some(returns), json!({})),
        json!(true)
    );
}

#[test]
fn rebase_preserves_a_renamed_projection_by_formula_identity() {
    let result = request(
        json!({"operation":"expressions","method":"rebase","from":1,"to":2,
        "source_fields":[{"name":"country","key":"original-country"}],"target_fields":[{"name":"renamed_country","key":"original-country"}],
        "graph":{"version":1,"expressions":{"nodes":{"1":{"tag":"field","plan":1,"name":"country"}},"next":2},"expression_roots":[1],"plans":[],"source":{"tag":"unit"}}}),
    );
    let id = result["values"][0].as_u64().unwrap() as usize;
    assert_eq!(
        result["expressions"]["nodes"][id.to_string()]["name"],
        "renamed_country"
    );
    assert_eq!(result["expressions"]["nodes"][id.to_string()]["plan"], 2);
}

#[test]
fn sql_rejects_cyclic_expression_graphs() {
    let error=dispatch(json!({"operation":"compile","graph":{"version":1,"dialect":"snowflake","plans":[{"id":1,"tag":"values","name":"Anchor","schema":[{"name":"id","kind":"number"}],"rows":[{"id":1}]}],"source":{"id":1,"tag":"plan"},"expressions":{"nodes":{"1":{"tag":"unary","operator":"NOT","operand":1}},"next":2},"entries":[{"name":"value","expression":1}]}})).unwrap_err();
    assert!(error.contains("cyclic"));
}
