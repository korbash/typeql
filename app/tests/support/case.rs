//! Public case construction, branch-local narrowing and saved Name repair.
use super::*;
fn provider(offset: u32, kind: &str) -> String {
    format!("local tq=require('typeql');local ns=tq.namespace('cases');ns.User=tq.dimension();ns.Bot=tq.dimension(ns.User);ns.Contact=tq.dimension();ns.Bot:with_namespace(ns):declare('owner',ns.Contact);ns.User:with_namespace(ns):declare('contact',ns.Contact);ns.Contact:with_namespace(ns):declare('email',tq.String);ns.User:with_namespace(ns):declare('flag',tq.Bool|nil);ns.Bot:with_namespace(ns):declare('only',tq.True);ns.User:with_namespace(ns):declare('amount',tq.Number);ns.Bot:with_namespace(ns):declare('raw',tq.{kind});tq.use('cases');ns.Bot:with_namespace(ns).value=ns.Bot.raw+{offset};return true")
}
const CONSUMER:&str="local tq=require('typeql');tq.use('cases');local User=tq.namespace('cases').User;local Bot=tq.namespace('cases').Bot;local out=User:with_namespace(tq.namespace('case_out'));out.email=User:case{{User:is(Bot),Bot.owner.email},default=User.contact.email};out.value=User:case{{User:is(Bot),Bot.value},default=0};out.scalar=User:case{{User.flag,User.amount},default=0};out.false_key=User:case{{false,99},{User.flag:is(tq.False),0},{User.flag:is(tq.True),1},default=2};out.missing=User:case{{User.flag}};out.partial=User:case{{Bot.only,1}};tq.namespace('case_out').defined=tq.one_of{User.flag,User.amount,User.flag};tq.namespace('case_out').empty=tq.one_of{User.flag:choose(nil,nil),User.flag:choose(nil,nil)};return true";
fn inspect(model: &Model, report: &Value, name: &str) -> Value {
    published_body(
        model,
        model.rpc(
            "typeql/inspect",
            json!({"cell":named(report,"case_out",name)}),
        ),
    )
}
fn saved(model: &Model, report: &Value) {
    assert!(
        !report["attempt"]["modules"]
            .as_array()
            .unwrap()
            .contains(&json!("demo.consumer")),
        "{report}"
    );
    assert_eq!(module_executions(&model.0, "demo.consumer"), 1);
}
#[test]
fn case_narrowing_keeps_the_receiver_domain_and_repairs_saved_names_without_consumer_lua() {
    let initial = provider(1, "Number");
    let model = Model::new(&[
        (
            "demo/model.lua",
            "require('demo.provider');require('demo.consumer');return true",
        ),
        ("demo/provider.lua", &initial),
        ("demo/consumer.lua", CONSUMER),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]), "{first}");
    for (name, nullable) in [
        ("email", false),
        ("value", false),
        ("scalar", false),
        ("false_key", false),
        ("missing", true),
        ("partial", true),
    ] {
        let value = inspect(&model, &first, name);
        assert_eq!(value["formula"]["operation"], "case", "{value}");
        assert!(value["formula"]["literals"].is_null());
        assert_eq!(
            value["result"]["type"]["Metric"]["domain"],
            json!({"Base":{"Declared":{"namespace":"cases","name":"User"}}}),
            "{value}"
        );
        assert_eq!(
            value["result"]["value"]["Metric"]["properties"]["nullable"], nullable,
            "{value}"
        );
        assert_eq!(
            value["result"]["value"]["Metric"]["source"],
            json!({"Input":value["formula"]["inputs"][0]["Cell"]}),
            "case cannot hoist a branch Filter: {value}"
        );
    }
    let email = inspect(&model, &first, "email");
    assert!(
        email["result"]["value"]["Metric"]["expression"]["Node"]["branches"][0]["then_value"]
            ["Apply"]
            .is_object(),
        "narrowed branch should use ordinary pullback without an extra null guard: {email}"
    );
    let changed = model.save("demo/provider.lua", &provider(2, "Number"));
    assert_eq!(changed["errors"], json!([]), "{changed}");
    saved(&model, &changed);
    assert_ne!(
        named(&first, "case_out", "value"),
        named(&changed, "case_out", "value")
    );
    assert_eq!(
        inspect(&model, &first, "email"),
        inspect(&model, &changed, "email")
    );
    let changed_cell = named(&changed, "case_out", "value");
    let broken = model.save("demo/provider.lua", &provider(2, "String"));
    saved(&model, &broken);
    assert!(!broken["errors"].as_array().unwrap().is_empty());
    assert!(
        inspect(&model, &broken, "value")["result"]["value"]["Error"]["message"].is_string(),
        "{broken}"
    );
    let repaired = model.save("demo/provider.lua", &provider(2, "Number"));
    assert_eq!(repaired["errors"], json!([]), "{repaired}");
    saved(&model, &repaired);
    assert_eq!(named(&repaired, "case_out", "value"), changed_cell);
    let rebound = provider(2, "Number").replace(
        "ns.Bot:with_namespace(ns).value=ns.Bot.raw+2",
        "ns.Bot:with_namespace(ns).value=ns.Bot.raw+3",
    );
    let rebound = model.save("demo/provider.lua", &rebound);
    assert_eq!(rebound["errors"], json!([]), "{rebound}");
    saved(&model, &rebound);
    assert_ne!(named(&rebound, "case_out", "value"), changed_cell);
    let restored = model.save("demo/provider.lua", &provider(2, "Number"));
    assert_eq!(restored["errors"], json!([]), "{restored}");
    saved(&model, &restored);
    assert_eq!(named(&restored, "case_out", "value"), changed_cell);
}
#[test]
fn case_public_literals_order_defaults_and_retired_names() {
    let source = r#"local tq=require('typeql')
local ns=tq.use('literals')
ns.Row=tq.dimension()
local Row=ns.Row:with_namespace(ns)
Row:declare('seed',tq.Number)
local out=Row:with_namespace(tq.namespace('case_out'))
local function literal(v) return Row.seed:eq(0):choose(v,v) end
out.ordered=Row:case{{false,99},{true,false},{true,'wrong'},default='wrong'}
out.false_matching=Row:case{{false,99},{literal(false):is(tq.False),0},{literal(false):is(tq.True),1},default=2}
out.text=Row:case{{literal('buy'):is('buy'),'site'},{literal('buy'):is('sell'),'user'}}
out.zero_matching=Row:case{{literal(0):is(0),''},default='wrong'}
out.missing_result=Row:case{{true}}
out.unmatched=Row:case{{false,1}}
out.nil_default=Row:case{{false,1},default=nil}
out.false_default=Row:case{default=false}
return out"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let valid = model.rebuild();
    assert_eq!(valid["errors"], json!([]), "{valid}");
    for (name, builtin, literal) in [
        ("ordered", "Bool", Some(json!(false))),
        ("false_matching", "Number", Some(json!(0))),
        ("text", "String", Some(json!("site"))),
        ("zero_matching", "String", Some(json!(""))),
        ("missing_result", "Null", None),
        ("unmatched", "Null", None),
        ("nil_default", "Null", None),
        ("false_default", "Bool", Some(json!(false))),
    ] {
        let cell = inspect(&model, &valid, name);
        let dtype = &cell["result"]["type"]["Metric"]["result"];
        if let Some(literal) = literal {
            assert_eq!(dtype["Set"]["tag"], "literal", "{name}");
            assert_eq!(dtype["Set"]["value"], literal, "{name}");
            assert_eq!(
                dtype["Set"]["primitive"],
                json!({"Base":{"Builtin":builtin}}),
                "{name}"
            );
        } else {
            assert_eq!(*dtype, json!({"Base":{"Builtin":builtin}}), "{name}");
        }
    }
    for retired in ["where", "map"] {
        let bad = source.replace(
            "return out",
            &format!("out.bad=out.text.{retired};return out"),
        );
        let report = model.save("demo/model.lua", &bad);
        assert!(
            has_error(&report, &format!("no metric {retired}")),
            "{report}"
        );
    }
    let report = model.save(
        "demo/model.lua",
        &source.replace("return out", "local retired=tq.case;return out"),
    );
    assert_eq!(report["errors"].as_array().unwrap().len(), 1);
    assert_eq!(
        report["errors"][0]["message"],
        "tq.case is not part of the API"
    );
}

#[test]
fn case_over_independent_base_union_uses_namespace_bindings_and_saved_substitution() {
    for union in ["ns.Human|ns.Bot", "tq.one_of{ns.Human,ns.Bot,ns.Human}"] {
        let mut initial = provider(1, "Number").replace(
            "ns.User=tq.dimension();ns.Bot=tq.dimension(ns.User);",
            &format!("ns.Human=tq.dimension();ns.Bot=tq.dimension();ns.User={union};"),
        );
        for (name, dtype) in [
            ("contact", "ns.Contact"),
            ("flag", "tq.Bool|nil"),
            ("amount", "tq.Number"),
        ] {
            let field = format!("ns.User:with_namespace(ns):declare('{name}',{dtype});");
            let replacement = format!(
                "local human,bot=ns.Human:with_namespace(ns),ns.Bot:with_namespace(ns);\
                 human:declare('base_{name}',{dtype});bot:declare('base_{name}',{dtype});\
                 ns.User:with_namespace(ns).{name}=ns.User:case{{{{ns.User:is(human),human.base_{name}}},{{ns.User:is(bot),bot.base_{name}}}}};"
            );
            initial = initial.replace(&field, &replacement);
        }
        let model = Model::new(&[
            (
                "demo/model.lua",
                "require('demo.provider');require('demo.consumer');return true",
            ),
            ("demo/provider.lua", &initial),
            ("demo/consumer.lua", CONSUMER),
        ]);
        let first = model.rebuild();
        assert_eq!(first["errors"], json!([]), "{first}");
        let defined = model.rpc(
            "typeql/inspect",
            json!({"cell":named(&first,"case_out","defined")}),
        );
        assert!(
            defined["result"]["value"]["Set"]["source"]["Union"]
                .as_array()
                .unwrap()
                .iter()
                .all(|part| part["Filter"].is_object()),
            "{defined}"
        );
        let empty = model.rpc(
            "typeql/inspect",
            json!({"cell":named(&first,"case_out","empty")}),
        );
        assert_eq!(
            empty["result"]["type"]["Set"]["Set"]["tag"], "empty",
            "{empty}"
        );
        let email = inspect(&model, &first, "email");
        assert_eq!(
            email["result"]["value"]["Metric"]["properties"]["nullable"], false,
            "{email}"
        );
        let changed = model.save(
            "demo/provider.lua",
            &initial.replace("ns.Bot.raw+1", "ns.Bot.raw+2"),
        );
        assert_eq!(changed["errors"], json!([]), "{changed}");
        saved(&model, &changed);
        let broken = model.save(
            "demo/provider.lua",
            &initial.replace("declare('raw',tq.Number)", "declare('raw',tq.String)"),
        );
        assert!(!broken["errors"].as_array().unwrap().is_empty(), "{broken}");
        saved(&model, &broken);
        let repaired = model.save("demo/provider.lua", &initial);
        assert_eq!(repaired["errors"], json!([]), "{repaired}");
        saved(&model, &repaired);
        assert_eq!(
            named(&first, "case_out", "value"),
            named(&repaired, "case_out", "value")
        );
    }
}

/// Gate 7.2: re-typing under assumptions keeps an ill-typed value only when
/// the case itself proves its branch unreachable. A type error in a reachable
/// branch is still reported where the branch is written.
#[test]
fn a_type_error_in_a_reachable_case_branch_is_still_diagnosed() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"local tq=require('typeql')
local ns=tq.namespace('probe')
ns.Item=tq.dimension()
tq.use(ns)
local Item=ns.Item:with_namespace(ns)
Item:declare('a',tq.Integer|tq.String)
Item:declare('b',tq.Integer|tq.String)
Item.x=Item:case{{Item.a:is(tq.String), Item.a:eq(5)}, default=false}
Item.z=Item:case{{Item.b:is(tq.Integer), Item.a:eq(5)}, default=false}
return ns.Item
"#,
    )]);
    crate::diagnostic_messages::assert_errors(
        &model.rebuild(),
        &["literal type Number is incompatible with expected String"],
    );
}
