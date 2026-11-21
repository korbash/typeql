//! Public nil exports, saved consumers and strict module error ownership.
use super::*;
fn provider(value: &str) -> String {
    format!("local tq=require('typeql')\nlocal ns=tq.namespace('nil_provider')\nns.Row=tq.dimension(tq.Number)\nns.Row.with_namespace(ns):declare('seed',tq.Number|nil)\ntq.use('nil_provider')\nns.Row.with_namespace(ns).value={value}\nreturn true\n")
}
const CONSUMER: &str = "local tq=require('typeql');tq.use('nil_provider');local f=assert(io.open('nil-consumer-calls','ab'));f:write('x');f:close();local out=tq.namespace('nil_provider').Row.with_namespace(tq.namespace('nil_out'));out.value=tq.namespace('nil_provider').Row.value:coalesce(nil,0,nil);return true";
fn inspect(model: &Model, report: &Value, ns: &str, name: &str) -> Value {
    model.rpc("typeql/inspect", json!({"cell":named(report,ns,name)}))
}
fn unchanged_consumer(model: &Model, report: &Value) {
    assert_eq!(
        report["attempt"]["modules"],
        json!(["demo.provider"]),
        "{report}"
    );
    assert_eq!(report["attempt"]["barriers"], 0, "{report}");
    assert_eq!(fs::read(model.0.join("nil-consumer-calls")).unwrap(), b"x");
}
#[test]
fn nil_export_replacement_reopen_and_comparison_error_repair_rebuild_saved_users() {
    let initial = provider("nil");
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
    let original = named(&first, "nil_provider", "value");
    let result = inspect(&model, &first, "nil_provider", "value");
    assert_eq!(result["formula"]["operation"], "formula");
    assert_eq!(
        result["formula"]["literals"],
        json!({"unique":false,"cube_measure":false})
    );
    let body = model.rpc(
        "typeql/inspect",
        json!({"cell":result["formula"]["inputs"][1]["Cell"]}),
    );
    assert_eq!(body["formula"]["operation"], "lift-literal");
    assert!(body["formula"]["literals"].is_null());
    let literal = model.rpc(
        "typeql/inspect",
        json!({"cell":body["formula"]["inputs"][1]["Cell"]}),
    );
    assert_eq!(literal["formula"]["operation"], "literal");
    assert!(literal["formula"]["literals"].is_null());
    assert!(
        result["result"]["type"]["Metric"]["domain"].is_object()
            || result["result"]["type"]["Metric"]["domain"].is_string(),
        "{result}"
    );
    let changed = model.save(
        "demo/provider.lua",
        &provider("ns.Row.seed:coalesce(nil,3,nil)"),
    );
    assert_eq!(changed["errors"], json!([]), "{changed}");
    unchanged_consumer(&model, &changed);
    assert_ne!(named(&changed, "nil_provider", "value"), original);
    let changed_result = inspect(&model, &changed, "nil_out", "value");
    assert!(
        changed_result["result"]["value"]["Metric"].is_object(),
        "{changed_result}"
    );
    let broken = model.save("demo/provider.lua", &provider("ns.Row.seed:eq(nil)"));
    unchanged_consumer(&model, &broken);
    assert!(broken["errors"].to_string().contains("x:is()"), "{broken}");
    let cause =
        inspect(&model, &broken, "nil_out", "value")["result"]["value"]["Error"]["message"].clone();
    assert!(
        cause.as_str().is_some_and(|e| e.contains("x:is()")),
        "{cause}"
    );
    let repaired = model.save("demo/provider.lua", &initial);
    assert_eq!(repaired["errors"], json!([]), "{repaired}");
    unchanged_consumer(&model, &repaired);
    assert_eq!(named(&repaired, "nil_provider", "value"), original);
    let final_result = inspect(&model, &repaired, "nil_out", "value")["result"].clone();
    assert!(model.command(&["owner", "stop"]).status.success());
    let reopened = model.rebuild();
    assert_eq!(reopened["errors"], json!([]));
    assert_eq!(reopened["attempt"]["modules_executed"], 0);
    assert_eq!(reopened["attempt"]["new_cells"], 0);
    assert_eq!(named(&reopened, "nil_provider", "value"), original);
    assert_eq!(
        inspect(&model, &reopened, "nil_out", "value")["result"],
        final_result
    );
    assert_eq!(fs::read(model.0.join("nil-consumer-calls")).unwrap(), b"x");
}
#[test]
fn undeclared_module_global_is_owned_error_and_repair_preserves_standards_require_and_external_reads(
) {
    let good="local tq=require('typeql');local helper=require('demo.helper');local n,a,b,c,d,e=helper.forward(nil,false,0,'',nil);assert(n==5 and a==nil and b==false and c==0 and d=='' and e==nil);assert(helper.forward()==0);declared=nil;local value=nil;assert(declared==nil and value==nil);assert(math.abs(-2)==2);assert(type(os.getenv('PATH'))=='string');local ns=tq.namespace('strict');ns.value=helper.value;return true";
    let helper="declared=nil;local tq=require('typeql');return {value=tq.String,forward=function(...) return select('#',...),... end}";
    let model = Model::new(&[
        ("demo/model.lua", "require('demo.provider');return true"),
        ("demo/provider.lua", good),
        ("demo/helper.lua", helper),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]), "{first}");
    let original = named(&first, "strict", "value");
    let broken = model.save(
        "demo/provider.lua",
        &good.replace("ns.value=helper.value", "ns.value=misspelled"),
    );
    assert!(
        broken["errors"]
            .to_string()
            .contains("undeclared global misspelled"),
        "{broken}"
    );
    assert!(
        broken["names"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r[0]["kind"] == "diagnostic" && r[0]["value"]["module"] == "demo.provider"),
        "{broken}"
    );
    let repaired = model.save("demo/provider.lua", good);
    assert_eq!(repaired["errors"], json!([]), "{repaired}");
    assert_eq!(named(&repaired, "strict", "value"), original);
    assert!(!repaired["names"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r[0]["kind"] == "diagnostic" && r[0]["value"]["module"] == "demo.provider"));
    let isolated = model.save(
        "demo/provider.lua",
        &good.replace(
            "declared=nil;local value=nil;assert(declared==nil and value==nil)",
            "local value=nil;assert(declared==nil and value==nil)",
        ),
    );
    assert!(
        isolated["errors"]
            .to_string()
            .contains("undeclared global declared"),
        "{isolated}"
    );
    assert_eq!(model.save("demo/provider.lua", good)["errors"], json!([]));
}

#[test]
fn omitted_nil_and_falsy_arguments_preserve_saved_expression_identity() {
    let source = r#"local tq = require('typeql')
local ns = tq.namespace('nil_arguments')
ns.Row = tq.dimension(tq.Number)
local Row = ns.Row.with_namespace(ns)
Row:declare('amount', tq.Number | nil)
Row:declare('label', nil | tq.String)
Row.round_omitted = Row.amount:round()
Row.round_nil = Row.amount:round(nil)
Row.coalesce_omitted = Row.amount:coalesce()
Row.coalesce_nil = Row.amount:coalesce(nil)
local totals = tq.Unit.with_namespace(ns)
totals.sum_omitted = Row.amount:sum{}
totals.sum_nil = Row.amount:sum{by=nil,suffix=nil,default=nil,format=nil}
return Row
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(report["attempt"]["barriers"], 0);
    let body = |name| {
        inspect(&model, &report, "nil_arguments", name)["formula"]["inputs"][1]["Cell"].clone()
    };
    assert_ne!(body("round_omitted"), body("round_nil"));
    assert_ne!(body("coalesce_omitted"), body("coalesce_nil"));
    assert_eq!(body("sum_omitted"), body("sum_nil"));
    let amount = inspect(&model, &report, "nil_arguments", "amount");
    let label = inspect(&model, &report, "nil_arguments", "label");
    for (field, base) in [(amount, "Number"), (label, "String")] {
        let alternatives = field["result"]["type"]["Metric"]["result"]["Set"]["parts"]
            .as_array()
            .unwrap();
        for kind in [base, "Null"] {
            assert!(
                alternatives
                    .iter()
                    .any(|part| part["Base"]["Builtin"] == kind),
                "{field}"
            );
        }
    }
}
