//! Provider substitutions update total checks without executing consumer Lua.
use super::*;
fn provider(offset: u64, target: &str, candidate: &str) -> String {
    format!("local tq=require('typeql')\nlocal core=tq.namespace('core')\ncore.Input=tq.dimension(tq.Number)\ncore.base=tq.metric(core.Input,tq.Number | tq.Null)\ncore.flag=tq.metric(core.Input,tq.Bool | tq.Null)\ncore.at=tq.metric(core.Input,{candidate})\ncore.anchor=tq.metric(core.Input,tq.Time)\ncore.Target={target}\ntq.use('core')\ncore.value=core.Input.base+{offset}\ncore.window=core.Input.anchor:parameter('window','Time window')\nreturn true\n")
}
const CONSUMER:&str="local tq=require('typeql')\ntq.use('core')\nlocal Input=tq.import('core','Input')\nlocal Target=tq.import('core','Target')\nlocal f=assert(io.open('membership-consumer-calls','ab'));f:write('x');f:close()\nlocal out=tq.namespace('out')\nout.member=tq.contains(Target,Input.value)\nout.present=Input.value:in_(tq.Number)\nout.absent=Input.value:not_in(tq.Number)\nout.null=Input.value:is_null()\nout.range=Input.window:contains(Input.at)\nout.defined=tq.contains(Input.flag,Input)\nout.grouped=tq.contains(tq.Number,Input.value:sum())\nreturn true\n";
fn inspect(model: &Model, report: &Value, name: &str) -> Value {
    model.rpc("typeql/inspect", json!({"cell":named(report,"out",name)}))
}
fn saved(model: &Model, report: &Value) {
    assert_eq!(
        report["attempt"]["modules"],
        json!(["demo.provider", "demo.model"]),
        "{report}"
    );
    assert_eq!(report["attempt"]["modules_executed"], 2);
    assert_eq!(
        fs::read(model.0.join("membership-consumer-calls")).unwrap(),
        b"x"
    );
    for (field, expected) in [
        ("factory_calls", 1),
        ("constructor_calls", 0),
        ("barriers", 0),
    ] {
        assert_eq!(report["attempt"][field], expected, "{report}");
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
#[test]
fn membership_provider_value_target_and_temporal_type_changes_recompute_without_consumer_lua() {
    let initial = provider(1, "tq.Number | tq.Null", "tq.Time | tq.Null");
    let model = Model::new(&[
        (
            "demo/model.lua",
            "require('demo.provider');require('demo.consumer');return true",
        ),
        ("demo/provider.lua", &initial),
        ("demo/consumer.lua", CONSUMER),
    ]);
    let first = model.rebuild();
    eprintln!("membership initial {}", first["attempt"]);
    // Owned application removes persisted native metric-instance/type/role rows.
    counters(&first, 3, 60, 1139, 0);
    assert_eq!(first["errors"], json!([]));
    for name in [
        "member", "present", "absent", "null", "range", "defined", "grouped",
    ] {
        let (label, hover) = hover_type(
            &model,
            "demo/consumer.lua",
            CONSUMER,
            &format!("out.{name}"),
        );
        assert_eq!(label, "false | true", "{hover}");
        let info = inspect(&model, &first, name);
        assert_eq!(
            info["result"]["value"]["Metric"]["properties"]["nullable"], false,
            "{info}"
        );
    }
    let old = inspect(&model, &first, "member");
    let body = model.save(
        "demo/provider.lua",
        &provider(2, "tq.Number | tq.Null", "tq.Time | tq.Null"),
    );
    eprintln!("membership body {}", body["attempt"]);
    // Typed native type projection retains one extra legacy row.
    counters(&body, 2, 8, 162, 8);
    assert_eq!(body["errors"], json!([]));
    saved(&model, &body);
    assert_ne!(
        named(&first, "out", "member"),
        named(&body, "out", "member")
    );
    assert_eq!(
        old["result"]["type_hash"],
        inspect(&model, &body, "member")["result"]["type_hash"]
    );
    let body_member = inspect(&model, &body, "member");
    let target = model.save(
        "demo/provider.lua",
        &provider(2, "tq.Bool | tq.Null", "tq.Time | tq.Null"),
    );
    eprintln!("membership target {}", target["attempt"]);
    // +4 objects, +3 role keys, +1 formula index and +1 formula key.
    counters(&target, 2, 2, 49, 2);
    assert_eq!(target["errors"], json!([]));
    saved(&model, &target);
    assert_ne!(
        named(&body, "out", "member"),
        named(&target, "out", "member")
    );
    assert_ne!(
        body_member["result"]["value"],
        inspect(&model, &target, "member")["result"]["value"]
    );
    let bad = model.save(
        "demo/provider.lua",
        &provider(2, "tq.Bool | tq.Null", "tq.String"),
    );
    eprintln!("membership invalid {}", bad["attempt"]);
    // +3 objects, +2 role keys, +1 formula index and +1 formula key.
    counters(&bad, 2, 3, 124, 4);
    saved(&model, &bad);
    assert!(
        bad["errors"]
            .to_string()
            .contains("temporal contains expects a temporal metric"),
        "{bad}"
    );
    assert_eq!(
        inspect(&model, &bad, "range")["result"]["value"]["Error"],
        "temporal contains expects a temporal metric"
    );
    let repaired = model.save(
        "demo/provider.lua",
        &provider(2, "tq.Bool | tq.Null", "tq.Time | tq.Null"),
    );
    eprintln!("membership repaired {}", repaired["attempt"]);
    counters(&repaired, 2, 4, 84, 3);
    assert_eq!(repaired["errors"], json!([]));
    saved(&model, &repaired);
    assert_eq!(
        named(&target, "out", "range"),
        named(&repaired, "out", "range")
    );
}
#[test]
fn shared_static_set_aliases_keep_separate_name_reads_and_retarget_declared_returns_without_lua() {
    let provider = |target: &str| {
        format!("local tq=require('typeql')\nlocal ns=tq.namespace('schema')\nns.Input=tq.dimension(tq.Number)\nns.value=tq.metric(ns.Input,tq.Number|tq.Null)\nns.A={target}\nns.B=tq.Number|tq.Null\nns.Alias=ns.A\nreturn true\n")
    };
    let consumer="local tq=require('typeql')\ntq.use('schema')\nlocal Input=tq.import('schema','Input')\nlocal A=tq.import('schema','A')\nlocal B=tq.import('schema','B')\nlocal f=assert(io.open('alias-consumer-calls','ab'));f:write('x');f:close()\nlocal out=tq.namespace('out')\nout.a=tq.contains(A,Input.value)\nout.b=tq.contains(B,Input.value)\nout.typed=tq.metric(Input,A)\nreturn true\n";
    let initial = provider("tq.Number|tq.Null");
    let model = Model::new(&[
        (
            "demo/model.lua",
            "require('demo.provider');require('demo.consumer');return true",
        ),
        ("demo/provider.lua", &initial),
        ("demo/consumer.lua", consumer),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]));
    assert_eq!(named(&first, "schema", "A"), named(&first, "schema", "B"));
    assert_eq!(
        named(&first, "schema", "A"),
        named(&first, "schema", "Alias")
    );
    assert_ne!(
        named(&first, "out", "a"),
        named(&first, "out", "b"),
        "the exact Name binding is an input even when both values share a Cell"
    );
    let before = inspect(&model, &first, "typed");
    let changed = model.save("demo/provider.lua", &provider("tq.Bool|tq.Null"));
    eprintln!("membership shared alias {}", changed["attempt"]);
    // The remaining typed native view adds one legacy objects row.
    counters(&changed, 2, 4, 82, 3);
    assert_eq!(changed["errors"], json!([]));
    assert_eq!(
        changed["attempt"]["modules"],
        json!(["demo.provider", "demo.model"])
    );
    assert_eq!(changed["attempt"]["barriers"], 0);
    assert_eq!(
        fs::read(model.0.join("alias-consumer-calls")).unwrap(),
        b"x"
    );
    assert_ne!(named(&first, "out", "a"), named(&changed, "out", "a"));
    assert_eq!(named(&first, "out", "b"), named(&changed, "out", "b"));
    assert_eq!(
        named(&changed, "schema", "A"),
        named(&changed, "schema", "Alias")
    );
    assert_ne!(
        named(&changed, "schema", "A"),
        named(&changed, "schema", "B")
    );
    let after = inspect(&model, &changed, "typed");
    assert_ne!(before["result"]["type_hash"], after["result"]["type_hash"]);
    let (label, hover) = hover_type(&model, "demo/consumer.lua", consumer, "out.typed");
    assert_eq!(label, "A", "{hover}");
}
#[test]
fn static_literal_membership_keeps_its_lua_boolean_barrier_and_reexecutes_the_reader() {
    let provider = |nullable: bool| {
        format!("local tq=require('typeql');local ns=tq.namespace('source');ns.Target=tq.Number{};return true",if nullable{"|tq.Null"}else{""})
    };
    let consumer="local tq=require('typeql');local Target=tq.import('source','Target');local f=assert(io.open('literal-reader','ab'));f:write('x');f:close();local native=require('typeql.native');local before=native.transport_totals().construction_methods;local present=tq.contains(Target,tq.null);local after=native.transport_totals().construction_methods;for _,method in ipairs{'module_graph:resolve','sets:contains_literal'} do assert((after[method] or 0)-(before[method] or 0)==1,method) end;assert(type(present)=='boolean');local ns=tq.namespace('literal');ns.Choice=present and tq.Bool or tq.Number;return true";
    let model = Model::new(&[
        (
            "demo/model.lua",
            "require('demo.provider');require('demo.consumer');return true",
        ),
        ("demo/provider.lua", &provider(true)),
        ("demo/consumer.lua", consumer),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]));
    let changed = model.save("demo/provider.lua", &provider(false));
    eprintln!("membership literal barrier {}", changed["attempt"]);
    assert_eq!(changed["errors"], json!([]));
    assert_eq!(fs::read(model.0.join("literal-reader")).unwrap(), b"xx");
    assert_eq!(
        changed["attempt"]["modules"],
        json!(["demo.provider", "demo.consumer", "demo.model"])
    );
    // Name materialization and the boolean literal check are two real Lua reads.
    for (field, expected) in [
        ("modules_executed", 3),
        ("new_cells", 1),
        ("deleted_cells", 2),
        ("writes", 40),
        ("factory_calls", 1),
        ("constructor_calls", 0),
        ("barriers", 2),
    ] {
        assert_eq!(
            changed["attempt"][field], expected,
            "{field}: {}",
            changed["attempt"]
        );
    }
    assert_ne!(
        named(&first, "literal", "Choice"),
        named(&changed, "literal", "Choice")
    );
}
