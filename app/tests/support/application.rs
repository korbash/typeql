//! Real provider edits substitute selected application inputs without consumer Lua.
use super::*;
fn provider(offset: u64, raw: &str) -> String {
    format!("local tq=require('typeql')\nlocal ns=tq.namespace('core')\nns.User=tq.dimension(tq.Number)\nns.Deal=tq.dimension(tq.Number)\nns.Other=tq.dimension(tq.Number)\nns.Deal.with_namespace(ns):declare('buyer',ns.User|nil)\nns.User.with_namespace(ns):declare('raw',tq.{raw})\ntq.use('core')\nns.User.with_namespace(ns).label=ns.User.raw+{offset}\nreturn true\n")
}
const CONSUMER:&str="local tq=require('typeql')\ntq.use('core')\nlocal Deal=tq.namespace('core').Deal\nlocal f=assert(io.open('apply-consumer-calls','ab'));f:write('x');f:close()\nlocal out=tq.namespace('out')\nDeal.with_namespace(out).label=Deal.buyer.label\nDeal.with_namespace(out).missing=Deal.buyer.label:is()\nreturn true\n";
fn inspect(model: &Model, report: &Value, name: &str) -> Value {
    published_body(
        model,
        model.rpc("typeql/inspect", json!({"cell":named(report,"out",name)})),
    )
}
fn saved(model: &Model, report: &Value) {
    assert_eq!(
        report["attempt"]["modules"],
        json!(["demo.provider"]),
        "{report}"
    );
    assert_eq!(report["attempt"]["barriers"], 0, "{report}");
    assert_eq!(
        fs::read(model.0.join("apply-consumer-calls")).unwrap(),
        b"x"
    );
}
#[test]
fn application_provider_body_rebinding_and_error_repair_preserve_consumer_lua_and_domain() {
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
    let before = inspect(&model, &first, "label");
    assert_eq!(before["formula"]["operation"], "member");
    assert_eq!(
        before["result"]["type"]["Metric"]["domain"],
        json!({"Base":{"Declared":{"namespace":"core","name":"Deal"}}})
    );
    assert_eq!(
        before["result"]["value"]["Metric"]["properties"]["nullable"],
        true
    );
    let changed = model.save("demo/provider.lua", &provider(2, "Number"));
    assert_eq!(changed["errors"], json!([]), "{changed}");
    saved(&model, &changed);
    let after = inspect(&model, &changed, "label");
    assert_ne!(
        named(&first, "out", "label"),
        named(&changed, "out", "label")
    );
    assert_eq!(before["result"]["type_hash"], after["result"]["type_hash"]);
    assert_ne!(before["result"]["value"], after["result"]["value"]);
    let broken = model.save("demo/provider.lua", &provider(2, "String"));
    saved(&model, &broken);
    let original = model.rpc(
        "typeql/inspect",
        json!({"cell":named(&broken,"core","label")}),
    )["result"]["value"]["Error"]["message"]
        .clone();
    assert!(original.is_string(), "{broken}");
    for name in ["label", "missing"] {
        assert_eq!(
            inspect(&model, &broken, name)["result"]["value"]["Error"]["message"],
            original
        );
    }
    let repaired = model.save("demo/provider.lua", &provider(2, "Number"));
    assert_eq!(repaired["errors"], json!([]), "{repaired}");
    saved(&model, &repaired);
    assert_eq!(
        named(&repaired, "out", "label"),
        named(&changed, "out", "label")
    );
    // A unique Name is rebound to another declaration; its domain is checked
    // after binding, and the prior immutable result remains independent.
    let other="local tq=require('typeql')\nlocal ns=tq.namespace('core')\nns.User=tq.dimension(tq.Number)\nns.Deal=tq.dimension(tq.Number)\nns.Other=tq.dimension(tq.Number)\nns.Deal.with_namespace(ns):declare('buyer',ns.User|nil)\nns.Other.with_namespace(ns):declare('label',tq.Number)\nreturn true\n";
    let disjoint = model.save("demo/provider.lua", other);
    saved(&model, &disjoint);
    assert!(
        inspect(&model, &disjoint, "label")["result"]["value"]["Error"]["message"]
            .as_str()
            .unwrap()
            .contains("not applicable")
    );
    let repaired = model.save("demo/provider.lua", &provider(2, "Number"));
    assert_eq!(repaired["errors"], json!([]), "{repaired}");
    saved(&model, &repaired);
    assert_eq!(
        named(&repaired, "out", "label"),
        named(&changed, "out", "label")
    );
}
