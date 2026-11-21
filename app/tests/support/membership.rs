//! Provider substitutions update total checks without executing consumer Lua.
use super::*;
fn provider(offset: u64, target: &str, candidate: &str) -> String {
    let target = if target == "core.Input.base:eq(nil)" {
        format!("tq.one_of{{{target},{target}}}")
    } else {
        target.to_owned()
    };
    format!("local tq=require('typeql')\nlocal core=tq.namespace('core')\ncore.Input=tq.dimension(tq.Number)\ncore.Input.with_namespace(core):declare('base',tq.Number |nil)\ncore.Input.with_namespace(core):declare('flag',tq.Bool |nil)\ncore.Input.with_namespace(core):declare('at',{candidate})\ncore.Input.with_namespace(core):declare('anchor',tq.Time)\ntq.use('core')\ncore.Target={target}\ncore.Input.with_namespace(core).value=core.Input.base+{offset}\ncore.Input.with_namespace(core).window=core.Input.anchor:parameter('window','Time window')\nreturn true\n")
}
const CONSUMER:&str="local tq=require('typeql')\ntq.use('core')\nlocal Input=tq.namespace('core').Input\nlocal Target=tq.namespace('core').Target\nlocal f=assert(io.open('membership-consumer-calls','ab'));f:write('x');f:close()\nlocal ns=tq.namespace('out');local out=Input.with_namespace(ns);local total=tq.Unit.with_namespace(ns)\nout.member=Input.value:is(Target)\nout.present=Input.value:is(tq.Number)\nout.absent=Input.value:is_not(tq.Number)\nout.null=Input.value:is()\nout.defined=Input:is(Input.flag)\ntotal.grouped=Input.value:sum():is(tq.Number)\nout.multiple=Input.value:is(nil,{false,0,''},Target)\nout.empty=Input.value:is({})\nout.nonempty=Input.value:is_not({})\nreturn true\n";
fn inspect(model: &Model, report: &Value, name: &str) -> Value {
    model.rpc("typeql/inspect", json!({"cell":named(report,"out",name)}))
}
fn saved(model: &Model, report: &Value) {
    assert_eq!(
        report["attempt"]["modules"],
        json!(["demo.provider"]),
        "{report}"
    );
    assert_eq!(report["attempt"]["modules_executed"], 1);
    assert_eq!(
        fs::read(model.0.join("membership-consumer-calls")).unwrap(),
        b"x"
    );
    for (field, expected) in [
        ("factory_calls", 0),
        ("constructor_calls", 0),
        ("barriers", 0),
    ] {
        assert_eq!(report["attempt"][field], expected, "{report}");
    }
}
#[test]
fn membership_provider_value_target_and_error_repair_recompute_without_consumer_lua() {
    let initial = provider(1, "tq.Number |nil", "tq.Time |nil");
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
    assert_eq!(first["attempt"]["barriers"], 0);
    assert_eq!(first["errors"], json!([]));
    for name in [
        "member", "present", "absent", "null", "defined", "grouped", "multiple", "empty",
        "nonempty",
    ] {
        let (label, hover) = hover_type(
            &model,
            "demo/consumer.lua",
            CONSUMER,
            &format!("{}.{name}", if name == "grouped" { "total" } else { "out" }),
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
        &provider(2, "tq.Number |nil", "tq.Time |nil"),
    );
    eprintln!("membership body {}", body["attempt"]);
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
    let retarget = model.save(
        "demo/provider.lua",
        &provider(2, "tq.String", "tq.Time|nil"),
    );
    assert_eq!(retarget["errors"], json!([]));
    saved(&model, &retarget);
    assert_ne!(
        named(&body, "out", "member"),
        named(&retarget, "out", "member")
    );
    let failed = model.save(
        "demo/provider.lua",
        &provider(2, "core.Input.base:eq(nil)", "tq.Time|nil"),
    );
    saved(&model, &failed);
    assert!(failed["errors"].to_string().contains("x:is()"), "{failed}");
    assert!(
        inspect(&model, &failed, "member")["result"]["value"]["Error"]["message"]
            .as_str()
            .is_some_and(|s| s.contains("x:is()"))
    );
    let repaired = model.save(
        "demo/provider.lua",
        &provider(2, "tq.Number|nil", "tq.Time|nil"),
    );
    assert_eq!(repaired["errors"], json!([]));
    saved(&model, &repaired);
    assert_eq!(
        named(&body, "out", "member"),
        named(&repaired, "out", "member")
    );
}

#[test]
fn shared_static_set_aliases_keep_separate_name_reads_and_retarget_declared_returns_without_lua() {
    let provider = |target: &str| {
        format!("local tq=require('typeql')\nlocal ns=tq.namespace('schema')\nns.Input=tq.dimension(tq.Number)\nns.Input.with_namespace(ns):declare('value',tq.Number|nil)\nns.A={target}\nns.B=tq.Number|nil\nns.Alias=ns.A\nreturn true\n")
    };
    let consumer="local tq=require('typeql')\ntq.use('schema')\nlocal Input=tq.namespace('schema').Input\nlocal A=tq.namespace('schema').A\nlocal B=tq.namespace('schema').B\nlocal f=assert(io.open('alias-consumer-calls','ab'));f:write('x');f:close()\nlocal out=tq.namespace('out')\nInput.with_namespace(out).a=Input.value:is(A)\nInput.with_namespace(out).b=Input.value:is(B)\nInput.with_namespace(out):declare('typed',A)\ntq.use('out',{only={'typed'}})\nlocal typed=Input.typed\nreturn true\n";
    let initial = provider("tq.Number|nil");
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
    let changed = model.save("demo/provider.lua", &provider("tq.Bool|nil"));
    eprintln!("membership shared alias {}", changed["attempt"]);
    // The remaining typed native view adds one legacy objects row.
    assert_eq!(changed["attempt"]["barriers"], 0);
    assert_eq!(changed["errors"], json!([]));
    assert_eq!(changed["attempt"]["modules"], json!(["demo.provider"]));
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
    let (label, hover) = hover_type(&model, "demo/consumer.lua", consumer, "Input.typed");
    assert_eq!(label, "A", "{hover}");
}

#[test]
fn public_membership_method_names_keep_unique_named_metric_precedence() {
    let source="local tq=require('typeql');local ns=tq.namespace('named_check');ns.Input=tq.dimension(tq.Number);ns.Input.with_namespace(ns):declare('is',tq.String);ns.Input.with_namespace(ns):declare('is_not',tq.Number);tq.use(ns);local out=tq.namespace('out');ns.Input.with_namespace(out).named_is=ns.Input.is;ns.Input.with_namespace(out).named_is_not=ns.Input.is_not;tq.use('out');local selected=ns.Input.named_is;local selected_not=ns.Input.named_is_not;return true";
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]));
    assert_eq!(
        hover_type(&model, "demo/model.lua", source, "ns.Input.named_is").0,
        "String"
    );
    assert_eq!(
        hover_type(&model, "demo/model.lua", source, "ns.Input.named_is_not").0,
        "Number"
    );
}
