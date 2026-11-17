//! Saved namespace changes exercise aggregate graph substitution, never consumer Lua.
use super::*;
fn provider(value: &str, key: &str) -> String {
    format!("local tq=require('typeql')\nlocal core=tq.namespace('core')\ncore.User=tq.dimension(tq.Number)\ncore.Deal=tq.dimension(tq.Number)\ncore.Deal.with_namespace(core):declare('base',tq.Integer)\ncore.Key={key}\ncore.Deal.with_namespace(core):declare('key',core.Key|nil)\ncore.Deal.with_namespace(core):declare('flag',tq.Bool)\ntq.use('core')\ncore.Deal.with_namespace(core).value={value}\nreturn true\n")
}
const CONSUMER:&str="local tq=require('typeql')\ntq.use('core')\nlocal Deal=tq.namespace('core').Deal\nlocal Key=tq.namespace('core').Key\nlocal Pair=Key*tq.Bool\nlocal f=assert(io.open('consumer-calls','ab'));f:write('x');f:close()\nlocal out=tq.namespace('out')\nKey.with_namespace(out).total=Deal.value:sum{by=Deal.key}\nPair.with_namespace(out).paired=Deal.value:sum{by=tq.pair(Deal.key,Deal.flag)}\ntq.Unit.with_namespace(out).all=Deal:count()\nKey.with_namespace(out).values=Deal.value:count{by=Deal.key}\nKey.with_namespace(out).distinct=Deal.value:uniq{by=Deal.key}\nKey.with_namespace(out).minimum=Deal.value:min{by=Deal.key}\nKey.with_namespace(out).maximum=Deal.value:max{by=Deal.key}\nKey.with_namespace(out).average=Deal.value:avg{by=Deal.key}\nKey.with_namespace(out).flags=Deal.flag:sum{by=Deal.key}\nKey.with_namespace(out).dependent=Key.total+1\ntq.use('out',{only={'total'}})\nlocal observed_total=Key.total\nreturn true\n";
fn inspect(model: &Model, report: &Value, name: &str) -> Value {
    published_body(model,model.rpc("typeql/inspect", json!({"cell":named(report,"out",name)})))
}
fn assert_consumer_unchanged(model: &Model, report: &Value) {
    assert_eq!(
        report["attempt"]["modules"],
        json!(["demo.provider", "demo.model"]),
        "{report}"
    );
    assert_eq!(report["attempt"]["modules_executed"], 2);
    assert_eq!(fs::read(model.0.join("consumer-calls")).unwrap(), b"x");
}
#[ignore = "step 5: 5.4 Key type-alias and product receiver operands lose Name dependencies; key changes leave paired/dependent domains stale"]
#[test]
fn aggregate_saved_provider_key_value_changes_and_repair_preserve_consumer_execution() {
    let initial = provider("core.Deal.base+1", "core.User");
    let model = Model::new(&[
        (
            "demo/model.lua",
            "require('demo.provider');require('demo.consumer');return true",
        ),
        ("demo/provider.lua", &initial),
        ("demo/consumer.lua", CONSUMER),
    ]);
    let cold = std::time::Instant::now();
    let first = model.rebuild();
    eprintln!(
        "aggregate cold build {:?}: {}",
        cold.elapsed(),
        first["attempt"]
    );
    assert_eq!(first["errors"], json!([]));
    // Owned application keeps source anchors for public Names, without native metric-instance/type/role rows.
    
    let total = inspect(&model, &first, "total");
    assert_eq!(total["formula"]["operation"], "call");
    assert_eq!(total["formula"]["literals"]["method"], "sum");
    assert_eq!(
        total["result"]["type"]["Metric"]["domain"],
        json!({"Base":{"Declared":{"namespace":"core","name":"User"}}})
    );
    let all = inspect(&model, &first, "all");
    assert_eq!(
        all["result"]["type"]["Metric"]["domain"],
        json!({"Base":{"Builtin":"Unit"}})
    );
    let (_, hover) = hover_type(&model, "demo/consumer.lua", CONSUMER, "Key.total");
    assert!(hover.contains("**Domain:** [`Key`]"), "{hover}");
    let body = provider("core.Deal.base+2", "core.User");
    let begin = std::time::Instant::now();
    let changed = model.save("demo/provider.lua", &body);
    let (_, hover) = hover_type(&model, "demo/consumer.lua", CONSUMER, "Key.total");
    eprintln!(
        "aggregate body edit-to-hover {:?}: {}",
        begin.elapsed(),
        changed["attempt"]
    );
    assert_eq!(changed["errors"], json!([]));
    assert_consumer_unchanged(&model, &changed);
    
    assert!(hover.contains("**Domain:** [`Key`]"), "{hover}");
    let changed_total = inspect(&model, &changed, "total");
    assert_ne!(
        named(&first, "out", "total"),
        named(&changed, "out", "total")
    );
    assert_eq!(
        total["result"]["type_hash"],
        changed_total["result"]["type_hash"]
    );
    assert_ne!(total["result"]["value"], changed_total["result"]["value"]);
    let key = provider("core.Deal.base+2", "tq.String");
    let changed_key = model.save("demo/provider.lua", &key);
    assert_eq!(changed_key["errors"], json!([]));
    assert_consumer_unchanged(&model, &changed_key);
    // Logical work is unchanged; ordinary fields no longer persist native row/declaration/type views.
    
    eprintln!("aggregate key change: {}", changed_key["attempt"]);
    let keyed = inspect(&model, &changed_key, "total");
    assert_eq!(
        keyed["result"]["type"]["Metric"]["domain"],
        json!({"Base":{"Builtin":"String"}})
    );
    assert_ne!(
        keyed["result"]["type_hash"],
        changed_total["result"]["type_hash"]
    );
    let (_, hover) = hover_type(&model, "demo/consumer.lua", CONSUMER, "Key.total");
    assert!(hover.contains("**Domain:** [`Key`]"), "{hover}");
    let broken = provider("core.Deal.with_namespace(core):declare('bad',tq.String)", "tq.String");
    let failed = model.save("demo/provider.lua", &broken);
    assert_consumer_unchanged(&model, &failed);
    
    eprintln!("aggregate invalid value: {}", failed["attempt"]);
    assert!(failed["errors"]
        .to_string()
        .contains("sum requires a numeric metric"));
    let rejected = inspect(&model, &failed, "total");
    assert_eq!(rejected["formula"]["operation"], "call");
    assert_eq!(rejected["formula"]["literals"]["method"], "sum");
    assert_eq!(
        rejected["result"]["value"]["Error"],
        "sum requires a numeric metric"
    );
    assert_eq!(
        inspect(&model, &failed, "dependent")["result"]["value"],
        rejected["result"]["value"]
    );
    let repaired = model.save("demo/provider.lua", &key);
    assert_eq!(repaired["errors"], json!([]));
    assert_consumer_unchanged(&model, &repaired);
    // Repair restores only the remaining expression views, without a declaration catalogue.
    
    eprintln!("aggregate repair: {}", repaired["attempt"]);
    assert_eq!(
        named(&repaired, "out", "total"),
        named(&changed_key, "out", "total")
    );
    assert_eq!(
        inspect(&model, &repaired, "total")["result"],
        keyed["result"]
    );
    // Two explicit reads: core.Deal and out.total. Saved changes recreate
    // only out.total; each read creation/deletion writes five graph rows.
    counters(&first, 3, 59, 964, 0);
    counters(&changed, 2, 11, 208, 11);
    counters(&changed_key, 2, 14, 198, 14);
    counters(&failed, 2, 11, 173, 12);
    counters(&repaired, 2, 12, 181, 11);
}

#[ignore = "step 4: 4.5 exact Name metadata, definition/completion and method hover rendering"]
#[test]
fn owned_metric_reader_keeps_name_docs_definitions_completion_and_method_hover() {
    let provider="local tq=require('typeql')\nlocal core=tq.namespace('core')\ncore.User=tq.dimension(tq.Number)\n--- Main score\ncore.score=tq.metric(core.User,tq.String)\n--- Alias score\ncore.alias=core.score\nreturn true\n";
    let consumer="local tq=require('typeql')\ntq.use('core',{only={'alias'}})\nlocal input=tq.import('core','User')\nlocal f=assert(io.open('consumer-calls','ab'));f:write('x');f:close()\nlocal value=input.alias\nlocal lowered=input.alias:lower()\nreturn true\n";
    let model = Model::new(&[
        (
            "demo/model.lua",
            "require('demo.provider');require('demo.consumer');return true",
        ),
        ("demo/provider.lua", provider),
        ("demo/consumer.lua", consumer),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]));
    let cell = named(&first, "core", "alias");
    assert_eq!(cell, named(&first, "core", "score"));
    for (source, doc, main) in [
        (provider.to_owned(), "Alias score", "Main score"),
        (
            provider
                .replace("Alias score", "Changed alias")
                .replace("Main score", "Changed main"),
            "Changed alias",
            "Changed main",
        ),
    ] {
        let report = model.save("demo/provider.lua", &source);
        assert_eq!(report["errors"], json!([]));
        for field in [
            "modules_executed",
            "new_cells",
            "factory_calls",
            "constructor_calls",
        ] {
            assert_eq!(
                report["attempt"][field].as_u64().unwrap_or(0),
                0,
                "{field}: {}",
                report["attempt"]
            );
        }
        assert_eq!(named(&report, "core", "alias"), cell);
        assert_eq!(fs::read(model.0.join("consumer-calls")).unwrap(), b"x");
        let (_, hover) = hover_type(&model, "demo/consumer.lua", consumer, "input.alias");
        assert!(hover.contains(doc) && !hover.contains(main), "{hover}");
        let (_, main_hover) = hover_type(&model, "demo/provider.lua", &source, "core.score");
        assert!(main_hover.contains(main), "{main_hover}");
        let definition = editor_at(
            &model,
            "textDocument/definition",
            "demo/consumer.lua",
            consumer,
            "input.alias",
        );
        assert_eq!(
            definition["uri"],
            typeql_lsp::platform::file_uri(&model.0.join("demo/provider.lua"))
        );
        assert_eq!(definition["range"]["start"]["line"], 6);
        let method = editor_at(
            &model,
            "textDocument/hover",
            "demo/consumer.lua",
            consumer,
            "input.alias:lower",
        );
        assert!(
            method["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("**method:** `lower()"),
            "{method}"
        );
        let completion = editor_at(
            &model,
            "textDocument/completion",
            "demo/consumer.lua",
            consumer,
            "local value=input.",
        );
        let alias = completion["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["label"] == "alias")
            .unwrap();
        assert!(
            alias["documentation"]["value"]
                .as_str()
                .unwrap()
                .contains(doc),
            "{alias}"
        );
    }
}

fn counters(report: &Value, modules: u64, cells: u64, writes: u64, deleted: u64) {
    for (field, expected) in [
        ("modules_executed", modules),
        ("new_cells", cells),
        ("writes", writes),
        ("deleted_cells", deleted),
        ("factory_calls", 1),
        ("constructor_calls", 0),
        ("barriers", 0),
    ] {
        assert_eq!(
            report["attempt"][field], expected,
            "{field}: {}",
            report["attempt"]
        );
    }
}

#[ignore = "step 4: 4.5 SDK inspection must project saved Name docs through receiver metric reads; Name metadata is active"]
#[test]
fn expression_export_comments_are_authoritative_in_sdk_inspection() {
    let provider="local tq=require('typeql')\nlocal ns=tq.namespace('docs')\ntq.use('docs')\nns.Item=tq.dimension(tq.Number)\nlocal Item=ns.Item\n--- This comment is overridden.\nns.amount=tq.metric(Item,tq.Number,{doc='Explicit amount'})\n--- Twice the amount.\nns.double=Item.amount*2\n--- Alias description.\nns.alias=ns.double\nns.bare=ns.double\nreturn true\n";
    let reader="local tq=require('typeql')\nlocal I=require('typeql.inspection')\nlocal ns=tq.namespace('docs')\nlocal original,alias=ns.double,ns.alias\nassert(I.describe(original).description=='Twice the amount.')\nassert(I.describe(alias).description=='Alias description.')\nassert(I.describe(ns.double).description=='Twice the amount.','double: '..tostring(I.describe(ns.double).description))\nassert(I.describe(ns.alias).description=='Alias description.','alias: '..tostring(I.describe(ns.alias).description))\nassert(I.describe(ns.bare).description==nil,'bare: '..tostring(I.describe(ns.bare).description))\nassert(I.describe(ns.amount).description=='Explicit amount','amount: '..tostring(I.describe(ns.amount).description))\nreturn true\n";
    let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.reader');return true"),("demo/provider.lua",provider),("demo/reader.lua",reader)]);
    let before=model.rebuild();assert_eq!(before["errors"],json!([]),"{}",before["errors"]);
    let changed=provider.replace("Twice the amount.","Changed expression.");
    let after=model.save("demo/provider.lua",&changed);assert_eq!(after["errors"],json!([]),"{}",after["errors"]);
    assert_eq!(named(&before,"docs","double"),named(&after,"docs","double"));
    for field in ["modules_executed","new_cells"] {assert_eq!(after["attempt"][field],0,"{after}");}
    let reader=reader.replace("Twice the amount.","Changed expression.");
    let verified=model.save("demo/reader.lua",&reader);assert_eq!(verified["errors"],json!([]),"{}",verified["errors"]);
}

#[test]
fn logical_namespace_expression_documentation_spec() {
    let model=Model::new(&[]);
    let output=model.raw("function describe(_,f) f() end;it=setmetatable({skip=function() end},{__call=function(_,name,f) if name=='publishes logical dimensions and metrics to the catalog and imports' or name=='publishes compound-domain metrics independently of a row owner' or name=='shares registration with export and reports the first binding on every replacement' then f() end end});require('spec.namespaces_spec')");
    assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
}

#[ignore = "step 5: 5.4 interface-driven Lua construction depends on the old semantic observation kernel"]
#[test]
fn logical_interface_operations_keep_the_symbolic_receiver() {
    let provider="local tq=require('typeql');local ns=tq.namespace('core');ns.Item=tq.dimension(tq.Number);ns.amount=tq.metric(ns.Item,tq.Number);return true";
    let reader="local tq=require('typeql');tq.use('core');local input=tq.import('core','Item');local value=input.amount;local info=value:interface();local out=tq.namespace('out');local found=false;for _,entry in ipairs(info.functions) do if entry.name=='floor' then out.rounded=entry.call();found=true end end;assert(found);return true";
    let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.reader');return true"),("demo/provider.lua",provider),("demo/reader.lua",reader)]);
    let report=model.rebuild();assert_eq!(report["errors"],json!([]),"{}",report["errors"]);named(&report,"out","rounded");
}
