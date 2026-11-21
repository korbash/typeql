//! Public structural components survive provider edits without consumer Lua.
use super::*;
fn provider(kind: &str, offset: u64, field: &str) -> String {
    format!("local tq=require('typeql')\nlocal ns=tq.namespace('core')\nns.Item=tq.dimension(tq.Number)\nns.Other=tq.dimension(tq.Number)\nns.Item.with_namespace(ns):declare('raw',tq.{kind})\nns.Item.with_namespace(ns):declare('other',tq.Integer)\nns.Other.with_namespace(ns):declare('link',ns.Item|nil)\ntq.use('core')\nns.Item.with_namespace(ns).payload=tq.tuple{{{field}=ns.Item.raw+{offset},seller=ns.Item.other,nested=tq.tuple{{amount=ns.Item.other,flag=false}}}}\nns.Item.with_namespace(ns).paired=tq.pair(ns.Item.raw,ns.Item.other)\nreturn true\n")
}
const CONSUMER:&str="local tq=require('typeql')\ntq.use('core')\nlocal Item=tq.namespace('core').Item\nlocal Other=tq.namespace('core').Other\nlocal f=assert(io.open('projection-calls','ab'));f:write('x');f:close()\nlocal out=tq.namespace('out')\nItem.with_namespace(out).buyer=Item.payload.buyer\nItem.with_namespace(out).seller=Item.payload.seller\nItem.with_namespace(out).nested=Item.payload.nested.amount\nItem.with_namespace(out).pair_left=Item.paired.left\nOther.with_namespace(out).pair_right=Other.link.paired.right\nItem.with_namespace(out).dependent=Item.payload.buyer+1\nreturn true\n";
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
    assert_eq!(fs::read(model.0.join("projection-calls")).unwrap(), b"x");
}
#[test]
fn public_projection_value_type_name_rebinding_errors_and_repair_use_saved_parent() {
    let initial = provider("Number", 1, "buyer");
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
    let before = inspect(&model, &first, "buyer");
    assert_eq!(
        before["formula"]["literals"]["projection"], true,
        "{before}"
    );
    assert_eq!(before["formula"]["inputs"].as_array().unwrap().len(), 1);
    assert_eq!(
        inspect(&model, &first, "pair_right")["result"]["value"]["Metric"]["properties"]
            ["nullable"],
        true
    );
    let changed = model.save("demo/provider.lua", &provider("Number", 2, "buyer"));
    saved(&model, &changed);
    assert_eq!(changed["errors"], json!([]), "{changed}");
    let after = inspect(&model, &changed, "buyer");
    assert_ne!(
        named(&first, "out", "buyer"),
        named(&changed, "out", "buyer")
    );
    assert_eq!(before["result"]["type_hash"], after["result"]["type_hash"]);
    let integer = model.save("demo/provider.lua", &provider("Integer", 2, "buyer"));
    saved(&model, &integer);
    assert_eq!(integer["errors"], json!([]), "{integer}");
    assert_ne!(
        after["result"]["type_hash"],
        inspect(&model, &integer, "buyer")["result"]["type_hash"]
    );
    let broken = model.save("demo/provider.lua", &provider("String", 2, "buyer"));
    saved(&model, &broken);
    let cause = inspect(&model, &broken, "buyer")["result"]["value"]["Error"]["message"].clone();
    assert!(cause.is_string(), "{broken}");
    assert_eq!(
        inspect(&model, &broken, "dependent")["result"]["value"]["Error"]["message"],
        cause
    );
    let repaired = model.save("demo/provider.lua", &provider("Integer", 2, "buyer"));
    saved(&model, &repaired);
    assert_eq!(repaired["errors"], json!([]), "{repaired}");
    assert_eq!(
        named(&integer, "out", "buyer"),
        named(&repaired, "out", "buyer")
    );
    let missing = model.save("demo/provider.lua", &provider("Integer", 2, "renamed"));
    saved(&model, &missing);
    assert!(
        inspect(&model, &missing, "buyer")["result"]["value"]["Error"]["message"]
            .as_str()
            .unwrap()
            .contains("no metric buyer")
    );
    assert!(inspect(&model, &missing, "seller")["result"]["value"]["Metric"].is_object());
    let rebound = provider("Integer", 2, "buyer").replace("ns.Item.raw+2", "ns.Item.other");
    let rebound = model.save("demo/provider.lua", &rebound);
    saved(&model, &rebound);
    assert_eq!(rebound["errors"], json!([]), "{rebound}");
    assert_ne!(
        named(&integer, "out", "buyer"),
        named(&rebound, "out", "buyer")
    );
    let foreign=provider("Integer",2,"buyer").lines().map(|line|if line.starts_with("ns.Item.with_namespace(ns).payload=") {"ns.Other.with_namespace(ns):declare('payload',tq.product{buyer=tq.Integer,seller=tq.Integer,nested=tq.product{amount=tq.Integer,flag=tq.Bool}})"}else{line}).collect::<Vec<_>>().join("\n");
    let foreign = model.save("demo/provider.lua", &foreign);
    saved(&model, &foreign);
    let cause = inspect(&model, &foreign, "buyer")["result"]["value"]["Error"]["message"].clone();
    assert!(
        cause
            .as_str()
            .is_some_and(|cause| cause.contains("not applicable")),
        "{foreign}"
    );
    assert_eq!(
        inspect(&model, &foreign, "dependent")["result"]["value"]["Error"]["message"],
        cause
    );
    let repaired = model.save("demo/provider.lua", &provider("Integer", 2, "buyer"));
    saved(&model, &repaired);
    assert_eq!(repaired["errors"], json!([]), "{repaired}");
}
