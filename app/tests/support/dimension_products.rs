use super::*;
fn provider(reverse: bool, name: &str) -> String {
    let (a, b) = if reverse {
        ("ns.B", "ns.A")
    } else {
        ("ns.A", "ns.B")
    };
    format!("\nlocal ns=tq.namespace('core')\nns.A=tq.dimension{{key=tq.Integer}}\nns.B=tq.dimension{{key=tq.Integer}}\nns:with_fields_in(ns).Product=tq.product{{{name}={a},seller={b}}}\nns.Same=ns.A*ns.A\nns.Nested=(ns.A*ns.B)*ns.A\nns.Static=tq.Number*tq.String\nns.A:with_namespace(ns):declare('score',tq.Number)\nreturn true\n")
}
const CONSUMER: &str="\ntq.use('core')\nlocal Product=tq.namespace('core').Product\nlocal Same=tq.namespace('core').Same\nlocal Nested=tq.namespace('core').Nested\nlocal Static=tq.namespace('core').Static\n\nlocal ns=tq.namespace('out');local out=Product:with_namespace(ns);local same=Same:with_namespace(ns);local nested=Nested:with_namespace(ns);local static=Static:with_namespace(ns)\nout.buyer=Product.buyer\nout.seller=Product.seller\nsame.left=Same[1]\nsame.right=Same[2]\nnested.nested=Nested[2]\nstatic.rounded=Static[1]:floor()\nout.score=Product.buyer.score\nout.reader=Product.buyer.score\nreturn true\n";
fn inspect(model: &Model, report: &Value, name: &str) -> Value {
    published_body(
        model,
        model.rpc("typeql/inspect", json!({"cell":named(report,"out",name)})),
    )
}
fn assert_product_inputs(model: &Model, report: &Value, product: &Value, expected: [&str; 2]) {
    let operands = product["formula"]["inputs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|input| {
            let read = model.rpc("typeql/inspect", json!({"cell":input["Cell"]}));
            (read["formula"]["operation"] == "named-value").then_some(read)
        })
        .collect::<Vec<_>>();
    assert_eq!(operands.len(), 2, "{product}");
    for (operand, name) in operands.iter().zip(expected) {
        let inputs = operand["formula"]["inputs"].as_array().unwrap();
        assert!(
            inputs.iter().any(|input| input["Name"]
                == json!({"kind":"object","value":{"namespace":"core","name":name}})),
            "{operand}"
        );
        assert!(
            inputs
                .iter()
                .any(|input| input["Cell"] == named(report, "core", name)),
            "{operand}"
        );
    }
}

#[test]
fn public_dimension_product_sources_and_projections_rebind_without_consumer_lua() {
    let first = provider(false, "buyer");
    let model = Model::new(&[
        (
            "demo/model.lua",
            "return true",
        ),
        ("demo/provider.lua", &first),
        ("demo/consumer.lua", CONSUMER),
    ]);
    let initial = model.rebuild();
    assert_eq!(initial["errors"], json!([]), "{initial}");
    let left = inspect(&model, &initial, "left");
    let right = inspect(&model, &initial, "right");
    assert_ne!(
        named(&initial, "out", "left"),
        named(&initial, "out", "right")
    );
    assert_eq!(left["result"]["type_hash"], right["result"]["type_hash"]);
    assert_eq!(left["formula"]["literals"]["projection"], true);
    let before = inspect(&model, &initial, "buyer");
    let product = model.rpc(
        "typeql/inspect",
        json!({"cell":named(&initial,"core","Product")}),
    );
    assert_product_inputs(&model, &initial, &product, ["A", "B"]);
    let parent = model.rpc(
        "typeql/inspect",
        json!({"cell":before["formula"]["inputs"][0]["Cell"]}),
    );
    assert_eq!(
        parent["formula"]["operation"], "named-value",
        "product receiver must retain its imported Name: {parent}"
    );
    assert!(
        parent["formula"]["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|input| input["Name"]
                == json!({"kind":"object","value":{"namespace":"core","name":"Product"}})),
        "{parent}"
    );
    let a = model.rpc("typeql/inspect", json!({"cell":named(&initial,"core","A")}));
    assert_eq!(
        before["result"]["type"]["Metric"]["result"],
        a["result"]["type"]["Set"]
    );
    let reversed = model.save("demo/provider.lua", &provider(true, "buyer"));
    assert_eq!(
        reversed["attempt"]["modules"],
        json!(["demo.provider"]),
        "{reversed}"
    );
    assert_eq!(module_executions(&model.0, "demo.consumer"), 1);
    assert_ne!(
        named(&initial, "core", "Product"),
        named(&reversed, "core", "Product")
    );
    let swapped = model.rpc(
        "typeql/inspect",
        json!({"cell":named(&reversed,"core","Product")}),
    );
    assert_product_inputs(&model, &reversed, &swapped, ["B", "A"]);
    let after = inspect(&model, &reversed, "buyer");
    let b = model.rpc(
        "typeql/inspect",
        json!({"cell":named(&reversed,"core","B")}),
    );
    assert_eq!(
        after["result"]["type"]["Metric"]["result"],
        b["result"]["type"]["Set"]
    );
    assert_ne!(before["result"]["type_hash"], after["result"]["type_hash"]);
    let cause = inspect(&model, &reversed, "score")["result"]["value"]["Error"]["message"].clone();
    assert_eq!(
        cause, "metric score is not applicable to receiver domain",
        "{reversed}"
    );
    let missing = model.save("demo/provider.lua", &provider(false, "renamed"));
    let cause = inspect(&model, &missing, "buyer")["result"]["value"]["Error"]["message"].clone();
    assert_eq!(cause, "no metric buyer", "{missing}");
    assert_eq!(
        inspect(&model, &missing, "score")["result"]["value"]["Error"]["message"],
        cause
    );
    assert!(inspect(&model, &missing, "seller")["result"]["value"]["Metric"].is_object());
    let repaired = model.save("demo/provider.lua", &first);
    assert_eq!(repaired["errors"], json!([]), "{repaired}");
    assert_eq!(
        named(&initial, "out", "buyer"),
        named(&repaired, "out", "buyer"),
        "before {} repaired {}",
        before,
        inspect(&model, &repaired, "buyer")
    );
    assert_eq!(module_executions(&model.0, "demo.consumer"), 1);
    assert!(
        hover_type(&model, "demo/consumer.lua", CONSUMER, "out.buyer")
            .0
            .contains('A')
    );
    let line = CONSUMER
        .lines()
        .position(|line| line.starts_with("out.reader="))
        .unwrap();
    let completion=model.rpc("textDocument/completion",json!({"textDocument":{"uri":typeql_lsp::platform::file_uri(&model.0.join("demo/consumer.lua"))},"position":{"line":line,"character":"out.reader=Product.buyer.".len()}}));
    let score = completion["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["label"] == "score")
        .unwrap_or_else(|| panic!("missing applicable score: {completion}"));
    assert!(
        score["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("full") && detail.contains("core.score")),
        "{score}"
    );
    let quiet = model.rebuild();
    assert_eq!(quiet["attempt"]["modules_executed"], 0);
    assert_eq!(quiet["attempt"]["new_cells"], 0);
}

#[test]
fn saved_local_structural_product_receiver_chain_has_hover() {
    let first = provider(false, "buyer");
    let model = Model::new(&[
        (
            "demo/model.lua",
            "return true",
        ),
        ("demo/provider.lua", &first),
        ("demo/consumer.lua", CONSUMER),
    ]);
    let before = model.rebuild();
    assert_eq!(before["errors"], json!([]));
    assert!(
        hover_type(&model, "demo/consumer.lua", CONSUMER, "Product.buyer")
            .0
            .contains('A')
    );
    assert!(
        hover_type(&model, "demo/consumer.lua", CONSUMER, "Nested[2]")
            .0
            .contains('B')
    );
    let after = model.rebuild();
    for field in ["revision", "cells", "names"] {
        assert_eq!(before[field], after[field], "{field}");
    }
    for field in ["modules_executed", "new_cells", "writes"] {
        assert_eq!(after["attempt"][field], 0, "{after}");
    }
    assert_eq!(module_executions(&model.0, "demo.consumer"), 1);
}

#[test]
fn multiplication_associations_and_product_call_have_one_formula_cell() {
    let source = r#"
local ns=tq.namespace('product')
ns.A=tq.dimension{key=tq.Integer}
ns.B=tq.dimension{key=tq.Integer}
ns.C=tq.dimension{key=tq.Integer}
local A,B,C=ns.A,ns.B,ns.C
ns.Left=(A*B)*C
ns.Right=A*(B*C)
ns.Chain=A*B*C
ns.Call=tq.product(A,B,C)
local pair=A*B
local first=pair[1]
ns.Reused=pair*C
return true
"#;
    let model = Model::new(&[("model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let left = named(&report, "product", "Left");
    for name in ["Right", "Chain", "Call", "Reused"] {
        assert_eq!(left, named(&report, "product", name), "{name}");
    }
}
