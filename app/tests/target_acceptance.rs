//! Saved logical operations use target namespace declarations and receiver publication.
//! Active source-graph acceptance is in file_visibility.rs.
//! Completed port map (old bodies removed rather than duplicated as ignores):
//! canonical arguments -> namespace_memo_canonical_arguments_recreate_collected_nominal_results;
//! contextual CSE/GC -> namespace_memo_structural_cse_keeps_both_caller_roots_until_last_removal;
//! retained second caller -> namespace_memo_retained_second_caller_does_not_retain_the_first_nominal;
//! nil/false slots -> exported_lua_function_preserves_nil_slots_false_and_symbolic_metric;
//! early publication -> module_replacement_keeps_outputs_redeclared_after_a_foreign_reference;
//! presentation -> namespace_memo_presentation_tracks_current_source_without_changing_identity.
//! C1-C4 and old barrier/lexical-nominal cases are superseded by that active suite.
use super::{lsp_binary::lsp_test_binary, saved_lsp::Lsp};
use serde_json::{json, Value};
use std::{fs, process::Command};

fn assert_clean_rebuild(lsp: &Lsp) {
    let report = lsp.rebuild();
    assert!(report["errors"].as_array().unwrap().is_empty(), "{report}");
}
fn project(entry: &str, files: &[(&str, &str)]) -> Lsp {
    let root = std::env::temp_dir().join(format!("typeql-target-{}", uuid::Uuid::new_v4()));
    let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("typeql.json"),
        json!({"library":sdk,"entrypoint":entry}).to_string(),
    )
    .unwrap();
    for (path, source) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }
    Lsp::connect(root, false)
}
impl Lsp {
    fn inspect(&mut self, id: i64, params: Value) -> Value {
        self.send(json!({"id":id,"method":"typeql/inspect","params":params}));
        let reply = self.response(id);
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].clone()
    }
    fn rebuild(&self) -> Value {
        let output = self.cli("rebuild");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
    fn run(&self, args: &[&str]) -> std::process::Output {
        Command::new(lsp_test_binary())
            .args(args)
            .current_dir(&self.root)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_SELECTED_CHECKER", "1")
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_STORE_FILE")
            .output()
            .unwrap()
    }
}
#[test]
fn c4_graph_only_invalid_result_is_diagnostic_and_cli_failure() {
    let provider="local tq=require('typeql')\nlocal p=tq.namespace('target');tq.set_default_namespace(p);tq.use(p)\np.Item=tq.dimension(tq.Number);local Item=p.Item\nItem:declare('id',tq.Number,{inverse=true})\nItem:declare('a',tq.Number)\nlocal view=p:only{'id','a'};local target=Item.with_namespace(view);local source=target:materialized_as{database='main',table='items'};local decoded=tq.file_namespace('decoded');target:from(source,function(read) local raw=read.with_namespace(source.columns);local out=read.with_namespace(decoded);out.id=raw.id;out.a=raw.a;return out end,{identity='id'});return true\n";
    let consumer="local tq=require('typeql');local ns=tq.use('target');ns.Item.with_namespace(ns).total=ns.Item.a+1;return true";
    let entry="local tq=require('typeql');require('demo.provider');require('demo.consumer');return tq.namespace('target').Item.with_namespace(tq.namespace('target'))";
    let mut lsp = project(
        "demo.model",
        &[
            ("demo/provider.lua", provider),
            ("demo/consumer.lua", consumer),
            ("demo/model.lua", entry),
        ],
    );
    assert_clean_rebuild(&lsp);
    lsp.saved(
        "demo/provider.lua",
        &provider.replace("Item:declare('a',tq.Number)\n", ""),
    );
    let rebuilt = lsp.rebuild();
    let id = owned_name_cell(&lsp.report(), "demo.consumer", "total");
    let observed = lsp.inspect(210, json!({"cell":id}));
    assert!(
        observed["result"]["value"]["Error"]["message"].is_string(),
        "{observed}"
    );
    let errors = lsp.inspect(211, json!({"module":"demo.consumer"}));
    assert!(
        errors.as_object().is_some_and(|e| !e.is_empty()),
        "graph-only Error was hidden: {observed}; diagnostics={errors}; rebuilt={rebuilt}"
    );
    assert_cli_model_error(
        &lsp,
        observed["result"]["value"]["Error"]["message"]
            .as_str()
            .unwrap(),
    );
    lsp.saved("demo/provider.lua", provider);
    assert_clean_rebuild(&lsp);
    assert!(lsp.run(&["check"]).status.success());
    assert!(lsp.run(&["sql"]).status.success());
}

#[test]
fn c4_provider_name_repair_rebuilds_errors_without_consumer_lua() {
    let provider="local tq=require('typeql')\nlocal p=tq.namespace('target');tq.set_default_namespace(p);tq.use(p)\np.Item=tq.dimension(tq.Number);local Item=p.Item\nItem:declare('safe',tq.Number)\nreturn {namespace=p,Item=Item}\n";
    let consumer="local tq=require('typeql')\nlocal ns=tq.use('target');tq.set_default_namespace(ns)\nlocal out=assert(io.open('consumer-executions','ab'));out:write('x');out:close()\nlocal Item=ns.Item;local i=Item\nItem.total=i.missing_metric+1\nItem.uses=i.total*2\nreturn true\n";
    let unrelated="local tq=require('typeql')\nlocal ns=tq.use('target');tq.set_default_namespace(ns)\nlocal i=ns.Item;ns.Item.unrelated=i.other_missing\nreturn true\n";
    let entry="local provider=require('demo.provider')\nrequire('demo.consumer')\nrequire('demo.unrelated')\nreturn provider.Item\n";
    let mut lsp = project(
        "demo.model",
        &[
            ("demo/model.lua", entry),
            ("demo/provider.lua", provider),
            ("demo/consumer.lua", consumer),
            ("demo/unrelated.lua", unrelated),
        ],
    );
    let cold = lsp.rebuild();
    assert!(
        !cold["errors"].to_string().contains("not a composition"),
        "{cold}"
    );
    assert_current_safe_interface(&mut lsp);
    let executions = fs::read(lsp.root.join("consumer-executions")).unwrap();
    let errors = lsp.inspect(201, json!({"module":"demo.consumer"}));
    let old_errors = errors
        .as_object()
        .unwrap()
        .values()
        .flat_map(|values| {
            values
                .as_array()
                .unwrap()
                .iter()
                .map(|value| value["cell"].clone())
        })
        .collect::<Vec<_>>();
    assert!(
        cold["errors"].to_string().contains("missing_metric"),
        "{cold}"
    );
    assert!(errors.as_object().is_some_and(|e| e.len() >= 2), "{errors}");
    let mut original = None;
    for candidates in errors.as_object().unwrap().values() {
        for candidate in candidates.as_array().unwrap() {
            let message = candidate["message"].as_str().unwrap();
            assert!(
                message.contains("missing_metric"),
                "dependent must retain first cause: {errors}"
            );
            if let Some(cause) = &original {
                assert_eq!(message, cause);
            } else {
                original = Some(message.to_owned());
            }
            let observed = lsp.inspect(202, json!({"cell":candidate["cell"]}));
            assert!(
                matches!(
                    observed["formula"]["operation"].as_str(),
                    Some("member" | "binary" | "formula")
                ),
                "error must retain original evaluable operation: {observed}"
            );
            assert!(
                observed["result"]["value"]["Error"]["message"].is_string(),
                "{observed}"
            );
        }
    }
    let unrelated_errors = lsp.inspect(203, json!({"module":"demo.unrelated"}));
    assert_cli_model_error(&lsp, original.as_deref().unwrap());
    let repaired = provider.replace(
        "return {namespace",
        "Item:declare('missing_metric',tq.Number)\nreturn {namespace",
    );
    for (source, broken) in [
        (repaired.as_str(), false),
        (provider, true),
        (repaired.as_str(), false),
    ] {
        lsp.saved("demo/provider.lua", source);
        let report = lsp.rebuild();
        assert_eq!(
            report["attempt"]["modules"],
            json!(["demo.provider"]),
            "{report}"
        );
        assert_eq!(
            fs::read(lsp.root.join("consumer-executions")).unwrap(),
            executions,
            "unchanged consumer executed"
        );
        let errors = lsp.inspect(204, json!({"module":"demo.consumer"}));
        assert_eq!(
            errors.as_object().is_some_and(|e| !e.is_empty()),
            broken,
            "{errors}"
        );
        assert_eq!(
            lsp.inspect(205, json!({"module":"demo.unrelated"})),
            unrelated_errors,
            "skipped module errors were erased"
        );
        assert_current_safe_interface(&mut lsp);
        if !broken {
            for old in &old_errors {
                assert!(
                    lsp.inspect(212, json!({"cell":old})).is_null(),
                    "repaired error cells must be collected"
                );
            }
        }
        for name in ["total", "uses"] {
            let id = module_cell(&lsp.report(), "demo.consumer", name);
            let observed = lsp.inspect(206, json!({"cell":id}));
            if broken {
                assert_eq!(
                    observed["result"]["value"]["Error"]["message"],
                    original.clone().unwrap()
                );
            } else {
                assert!(
                    observed["result"]["value"]["Metric"].is_object(),
                    "{observed}"
                );
                assert!(
                    observed["result"]["type"]["Metric"].is_object(),
                    "{observed}"
                );
            }
        }
    }
}

fn assert_current_safe_interface(lsp: &mut Lsp) {
    let safe = module_cell(&lsp.report(), "demo.provider", "safe");
    let result = lsp.inspect(209, json!({"cell":safe}));
    assert!(result["result"]["value"]["Metric"].is_object(), "{result}");
}

fn assert_cli_model_error(lsp: &Lsp, cause: &str) {
    for args in [vec!["check"], vec!["sql"]] {
        let output = lsp.run(&args);
        let diagnostic = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            !output.status.success(),
            "{args:?} accepted a model error: {diagnostic}"
        );
        assert!(
            diagnostic.contains(cause),
            "{args:?} must fail for the original model cause {cause}: {diagnostic}"
        );
    }
}

// A changed provider and unchanged consumer distinguish graph propagation from
// running the consumer's Lua constructor again.
fn cross_module_graph() -> Lsp {
    let provider = "local tq=require('typeql')\nlocal p=tq.namespace('target');tq.set_default_namespace(p);tq.use(p)\np.Item=tq.dimension(tq.Number);local Item=p.Item\nItem:declare('a',tq.Number)\np.Output=tq.dimension(tq.Number);local Output=p.Output;return {namespace=p,Item=Item,Output=Output}\n";
    let consumer = "local tq=require('typeql')\nlocal ns=tq.use('target');tq.set_default_namespace(ns)\nlocal Item=ns.Item;local i=Item\nItem.total=i.a+1\nreturn true\n";
    let entry =
        "local provider=require('demo.provider')\nrequire('demo.consumer')\nreturn provider.Item\n";
    let lsp = project(
        "demo.model",
        &[
            ("demo/model.lua", entry),
            ("demo/provider.lua", provider),
            ("demo/consumer.lua", consumer),
        ],
    );
    assert_clean_rebuild(&lsp);
    lsp
}
fn module_cell(report: &Value, module: &str, name: &str) -> Value {
    report["cells"][module]
        .as_object()
        .unwrap_or_else(|| panic!("missing module {module}: {report}"))
        .iter()
        .find(|(key, _)| {
            key.rsplit("::")
                .next()
                .is_some_and(|key| key.split('\0').next() == Some(name))
        })
        .unwrap_or_else(|| panic!("missing {module}.{name}: {report}"))
        .1
        .clone()
}
fn change_provider(lsp: &mut Lsp) {
    let source = fs::read_to_string(lsp.root.join("demo/provider.lua")).unwrap();
    lsp.saved(
        "demo/provider.lua",
        &source.replace("'a',tq.Number", "'a',tq.Integer"),
    );
}

fn assert_saved_basic_operation(
    expression: &str,
    returns: &str,
    operation: &str,
    expected_plan: Value,
) {
    let provider="local tq=require('typeql')\nlocal p=tq.namespace('target');tq.set_default_namespace(p);tq.use(p)\np.Item=tq.dimension(tq.Number);local Item=p.Item\nItem:declare('a',tq.Number)\nreturn {namespace=p,Item=Item}\n";
    let consumer=format!("local tq=require('typeql')\nlocal ns=tq.use('target');tq.set_default_namespace(ns)\nlocal Item=ns.Item;local i=Item\nlocal out=assert(io.open('consumer-executions','ab'));out:write('x');out:close()\nItem.total={expression}\nreturn true\n");
    let entry =
        "local provider=require('demo.provider')\nrequire('demo.consumer')\nreturn provider.Item\n";
    let mut lsp = project(
        "demo.model",
        &[
            ("demo/model.lua", entry),
            ("demo/provider.lua", provider),
            ("demo/consumer.lua", &consumer),
        ],
    );
    assert_clean_rebuild(&lsp);
    let executions = fs::read(lsp.root.join("consumer-executions")).unwrap();
    let old = module_cell(&lsp.report(), "demo.consumer", "total");
    let original = lsp.inspect(220, json!({"cell":old}));
    assert!(
        original["result"]["value"]["Metric"].is_object(),
        "{original}"
    );
    let body = original["formula"]["inputs"][1]["Cell"].clone();
    let body = lsp.inspect(221, json!({"cell":body}));
    assert_eq!(body["formula"]["operation"], operation, "{body}");
    let expected = lsp.inspect(223, json!({"namespace":"@sdk","name":returns}));
    let expected = lsp.inspect(224, json!({"cell":expected[0]["cell"]}));
    assert_eq!(
        body["result"]["type"]["Metric"]["result"], expected["result"]["type"]["Set"],
        "exact public result type: {body}"
    );
    let plan = &body["result"]["value"]["Metric"]["expression"]["Node"];
    for (key, value) in expected_plan.as_object().unwrap() {
        let actual = if key == "negated" {
            plan.get(key).cloned().unwrap_or(json!(false))
        } else {
            plan[key].clone()
        };
        assert_eq!(&actual, value, "exact operation plan: {body}");
    }
    fn has_literal(plan: &Value, value: &Value) -> bool {
        if plan["tag"] == "literal" && &plan["value"] == value
            || plan["tag"] == "null" && value.is_null()
        {
            return true;
        }
        match plan {
            Value::Array(values) => values.iter().any(|node| has_literal(node, value)),
            Value::Object(values) => values.values().any(|node| has_literal(node, value)),
            _ => false,
        }
    }
    for literal in body["formula"]["literals"]["arguments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|argument| argument.get("Scalar"))
    {
        assert!(
            has_literal(plan, literal),
            "literal changed or disappeared: {literal}; {body}"
        );
    }

    change_provider(&mut lsp);
    assert_clean_rebuild(&lsp);
    let after = lsp.report();
    assert_eq!(
        after["attempt"]["modules"],
        json!(["demo.provider"]),
        "{after}"
    );
    assert_eq!(
        fs::read(lsp.root.join("consumer-executions")).unwrap(),
        executions
    );
    let new = module_cell(&after, "demo.consumer", "total");
    assert_ne!(old, new);
    let changed = lsp.inspect(222, json!({"cell":new}));
    assert!(
        changed["result"]["value"]["Metric"].is_object(),
        "{changed}"
    );
    assert_eq!(
        changed["result"]["type"]["Metric"]["domain"],
        original["result"]["type"]["Metric"]["domain"],
        "inferred result changes retain the declaration domain"
    );
}

#[test]
fn c2_saved_conditionals_recompute_without_consumer_lua() {
    for expression in [
        "i.a:gt(0):choose(i.a,i.a)",
        "(function() local condition=i.a:gt(0); return condition:choose(i.a,i.a) end)()",
    ] {
        assert_saved_basic_operation(expression, "Number", "call", json!({"tag":"case"}));
    }
}

#[test]
fn c2_saved_coalesce_recomputes_without_consumer_lua() {
    for expression in [
        "i.a:coalesce(0)",
        "(function() local value=i.a; return value:coalesce(0) end)()",
    ] {
        assert_saved_basic_operation(expression, "Number", "call", json!({"tag":"coalesce"}));
    }
}

#[test]
fn c2_saved_unary_recomputes_without_consumer_lua() {
    assert_saved_basic_operation(
        "-i.a",
        "Number",
        "unary",
        json!({"tag":"unary","operator":"-"}),
    );
}

#[test]
fn c2_saved_basic_calls_recompute_without_consumer_lua() {
    for (expression, returns, plan) in [
        (
            "i.a:floor()",
            "Integer",
            json!({"tag":"call","name":"floor"}),
        ),
        (
            "(function() local value=i.a; return value:floor() end)()",
            "Integer",
            json!({"tag":"call","name":"floor"}),
        ),
        ("i.a:ceil()", "Integer", json!({"tag":"call","name":"ceil"})),
        ("i.a:abs()", "Number", json!({"tag":"call","name":"abs"})),
        (
            "i.a:round()",
            "Integer",
            json!({"tag":"call","name":"round"}),
        ),
        (
            "i.a:round(2)",
            "Number",
            json!({"tag":"call","name":"round"}),
        ),
        ("i.a:eq(0)", "Bool", json!({"tag":"compare","operator":"="})),
        (
            "i.a:ne(0)",
            "Bool",
            json!({"tag":"compare","operator":"<>"}),
        ),
        ("i.a:lt(0)", "Bool", json!({"tag":"compare","operator":"<"})),
        (
            "i.a:lte(0)",
            "Bool",
            json!({"tag":"compare","operator":"<="}),
        ),
        ("i.a:gt(0)", "Bool", json!({"tag":"compare","operator":">"})),
        (
            "i.a:gte(0)",
            "Bool",
            json!({"tag":"compare","operator":">="}),
        ),
        (
            "i.a:eq(0):and_(false)",
            "Bool",
            json!({"tag":"boolean","operator":"AND"}),
        ),
        (
            "i.a:eq(0):or_(false)",
            "Bool",
            json!({"tag":"boolean","operator":"OR"}),
        ),
        (
            "i.a:eq(0):not_()",
            "Bool",
            json!({"tag":"unary","operator":"NOT"}),
        ),
        (
            "i.a:is()",
            "Bool",
            json!({"tag":"null_check","negated":false}),
        ),
        (
            "i.a:is_not()",
            "Bool",
            json!({"tag":"null_check","negated":true}),
        ),
        (
            "i.a:to_string():lower():upper():strip()",
            "String",
            json!({"tag":"call","name":"trim"}),
        ),
        (
            "i.a:to_string():substring(1,2)",
            "String",
            json!({"tag":"call","name":"substring"}),
        ),
        (
            "i.a:to_string():contains('')",
            "Bool",
            json!({"tag":"call","name":"contains"}),
        ),
        (
            "i.a:to_string():regexp_like('')",
            "Bool",
            json!({"tag":"call","name":"regexp_like"}),
        ),
        (
            "i.a:to_string():split_part(',',1)",
            "String",
            json!({"tag":"call","name":"split_part"}),
        ),
        (
            "i.a:to_string():to_number()",
            "Number",
            json!({"tag":"call","name":"to_number"}),
        ),
        (
            "i.a:to_string():to_boolean()",
            "Bool",
            json!({"tag":"call","name":"cast_boolean"}),
        ),
    ] {
        assert_saved_basic_operation(expression, returns, "call", plan);
    }
}
#[test]
fn c2_cross_module_descendants_rebuild_without_executing_unchanged_lua() {
    let mut lsp = cross_module_graph();
    let before = lsp.report();
    let old = module_cell(&before, "demo.consumer", "total");
    change_provider(&mut lsp);
    let rebuilt = lsp.rebuild();
    let after = lsp.report();
    assert!(
        rebuilt["errors"].as_array().unwrap().is_empty(),
        "{rebuilt}"
    );
    assert_eq!(
        after["attempt"]["modules"],
        json!(["demo.provider"]),
        "unchanged consumer must run zero Lua: {}",
        after["attempt"]
    );
    assert_eq!(after["attempt"]["modules_executed"], 1);
    let new = module_cell(&after, "demo.consumer", "total");
    assert_ne!(old, new);
    assert!(lsp.inspect(5, json!({"cell":new}))["result"]["value"].is_object());
    assert_eq!(
        lsp.inspect(6, json!({"cell":new}))["formula"]["inputs"].is_array(),
        true
    );
}
// An exported factory has an observable execution side effect: the module
// counter alone cannot distinguish native graph evaluation from factory replay.
#[test]
fn c2_an_unchanged_exported_factory_body_executes_zero_times() {
    let provider = "local tq=require('typeql')\nlocal p=tq.namespace('target');p.Item=tq.dimension(tq.Number);p.Item.with_namespace(p):declare('a',tq.Number);return {p=p,Item=p.Item}\n";
    let consumer = "local tq=require('typeql')\ntq.use('target')\nreturn function(Item) local out=assert(io.open('consumer-executions','ab'));out:write('x');out:close();Item.with_namespace(tq.file_namespace('computed')).total=Item.a+1 end\n";
    let entry = "local provider=require('demo.provider')\nrequire('demo.consumer')(provider.Item)\nreturn provider.Item\n";
    let mut lsp = project(
        "demo.model",
        &[
            ("demo/model.lua", entry),
            ("demo/provider.lua", provider),
            ("demo/consumer.lua", consumer),
        ],
    );
    assert_clean_rebuild(&lsp);
    let executions = fs::read(lsp.root.join("consumer-executions")).unwrap();
    assert!(!executions.is_empty());
    let old = module_cell(&lsp.report(), "demo.consumer", "total");
    change_provider(&mut lsp);
    assert_clean_rebuild(&lsp);
    assert_eq!(
        fs::read(lsp.root.join("consumer-executions")).unwrap(),
        executions,
        "unchanged exported factory body must not execute during graph substitution"
    );
    assert_ne!(module_cell(&lsp.report(), "demo.consumer", "total"), old);
}

fn returned_factory(named: bool) -> Lsp {
    let provider="local tq=require('typeql')\nlocal p=tq.namespace('target');p.Item=tq.dimension(tq.Number);local a=p.Item.with_namespace(p):declare('a',tq.Number);return {Item=p.Item,a=a}\n";
    let result = if named { "a" } else { "Item.a+1" };
    let consumer=format!("local tq=require('typeql')\ntq.use('target')\nreturn function(Item,a) local out=assert(io.open('consumer-executions','ab'));out:write('x');out:close();return {result} end\n");
    let entry="local tq=require('typeql')\nlocal provider=require('demo.provider')\nlocal consumer=require('demo.consumer')\nlocal out=provider.Item.with_namespace(tq.file_namespace('output'));out.total=consumer(provider.Item,provider.a);return out\n";
    let lsp = project(
        "demo.model",
        &[
            ("demo/model.lua", entry),
            ("demo/provider.lua", provider),
            ("demo/consumer.lua", &consumer),
        ],
    );
    assert_clean_rebuild(&lsp);
    lsp
}
fn consumer_cache_roots(report: &Value) -> Vec<(String, String, Value)> {
    report["names"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| {
            let key = &row[0];
            (key["kind"] == "project"
                && key["value"]["kind"] == "call_output"
                && row[2]["metadata"]["kind"] == "call-output"
                && row[2]["metadata"]["declared_by"] == "demo.model")
                .then(|| {
                    (
                        key["value"]["value"]["call"].as_str().unwrap().into(),
                        key["value"]["value"]["name"].as_str().unwrap().into(),
                        row[2]["cell"].clone(),
                    )
                })
        })
        .collect()
}
fn no_call_cache_name_inputs(lsp: &mut Lsp, cell: &Value) {
    let value = lsp.inspect(71, json!({"cell":cell}));
    for input in value["formula"]["inputs"].as_array().unwrap() {
        assert!(
            !(input["Name"]["kind"] == "project"
                && input["Name"]["value"]["kind"] == "call_output"),
            "memo metadata cannot affect user formula identity: {value}"
        );
    }
}
#[test]
fn c2_anonymous_factory_outputs_follow_graph_rewrites_and_survive_another_memo_hit() {
    let mut lsp = returned_factory(false);
    let executions = fs::read(lsp.root.join("consumer-executions")).unwrap();
    assert!(!executions.is_empty());
    let roots = consumer_cache_roots(&lsp.report());
    assert_eq!(
        roots.len(),
        1,
        "one anonymous returned cell has one ordinary cache Name root"
    );
    let (namespace, name, old) = &roots[0];
    no_call_cache_name_inputs(&mut lsp, old);
    change_provider(&mut lsp);
    assert_clean_rebuild(&lsp);
    assert_eq!(
        fs::read(lsp.root.join("consumer-executions")).unwrap(),
        executions,
        "unchanged anonymous-return factory body must execute zero Lua"
    );
    let new = lsp.inspect(72, json!({"call":namespace,"name":name}))[0]["cell"].clone();
    assert_ne!(new, *old);
    assert!(
        lsp.inspect(73, json!({"cell":old})).is_null(),
        "old anonymous result must be collected after both output and total roots move"
    );
    no_call_cache_name_inputs(&mut lsp, &new);
    let source = fs::read_to_string(lsp.root.join("demo/provider.lua")).unwrap();
    lsp.saved(
        "demo/provider.lua",
        &source.replace("'a',tq.Integer", "'a',tq.Number"),
    );
    assert_clean_rebuild(&lsp);
    assert_eq!(
        fs::read(lsp.root.join("consumer-executions")).unwrap(),
        executions,
        "a later wave must hit the memo through its current Name, even after old r was GC'd"
    );
    let current = lsp.inspect(74, json!({"call":namespace,"name":name}))[0]["cell"].clone();
    assert!(!current.is_null());
    assert!(!lsp.inspect(75, json!({"cell":current})).is_null());
    let source = fs::read_to_string(lsp.root.join("demo/model.lua")).unwrap();
    lsp.saved("demo/model.lua", &format!("local marker=1;{source}"));
    assert_clean_rebuild(&lsp);
    assert_eq!(
        fs::read(lsp.root.join("consumer-executions")).unwrap(),
        executions,
        "memo-only wave must decode current owned output"
    );
    assert!(lsp.report()["attempt"]["memo_hits"].as_u64() > Some(0));
    assert_eq!(lsp.report()["attempt"]["modules"], json!(["demo.model"]));
}
#[test]
fn c2_named_factory_outputs_keep_the_original_symbolic_name() {
    let mut lsp = returned_factory(true);
    let executions = fs::read(lsp.root.join("consumer-executions")).unwrap();
    assert!(!executions.is_empty());
    assert!(
        consumer_cache_roots(&lsp.report()).is_empty(),
        "an already named result must retain its original Name instead of a cache alias"
    );
    change_provider(&mut lsp);
    assert_clean_rebuild(&lsp);
    assert_eq!(
        fs::read(lsp.root.join("consumer-executions")).unwrap(),
        executions
    );
    let report = lsp.report();
    let selected = module_cell(&report, "demo.provider", "a");
    let domain = report["names"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|entry| {
            (entry[0] == "target" && entry[2]["cell"] == selected)
                .then(|| entry[1].as_str()?.strip_prefix("a\0"))
                .flatten()
        })
        .expect("saved metric domain");
    let total = module_cell(&report, "demo.model", "total");
    let formula = lsp.inspect(76, json!({"cell":total}))["formula"].clone();
    let read = lsp.inspect(78, json!({"cell":formula["inputs"][1]["Cell"]}));
    assert_eq!(read["formula"]["operation"], "named-value");
    let inputs = read["formula"]["inputs"].as_array().unwrap();
    assert!(
        inputs.iter().any(|input| input["Name"]
            == json!({"kind":"metric","value":{"namespace":"target","name":"a","domain":domain}})),
        "{read}"
    );
    assert!(
        inputs.iter().any(|input| input["Cell"] == selected),
        "named return must select the new a: {read}"
    );
    no_call_cache_name_inputs(&mut lsp, &total);
    assert!(consumer_cache_roots(&report).is_empty());
}

fn owned_name_cell(report: &Value, module: &str, name: &str) -> Value {
    report["names"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| {
            row[1]
                .as_str()
                .is_some_and(|key| key.split('\0').next() == Some(name))
                && row[2]["metadata"]["declared_by"] == module
        })
        .unwrap_or_else(|| panic!("missing owned {module}.{name}: {report}"))[2]["cell"]
        .clone()
}

#[test]
fn c2_same_name_and_domain_with_different_call_arguments_reports_duplicate_publication() {
    let provider="local tq=require('typeql');local p=tq.namespace('target');p.Item=tq.dimension(tq.Number);return {p=p,Item=p.Item}";
    let declare="local tq=require('typeql');return function(p,Item,kind) return Item.with_namespace(p):declare('a',kind=='integer' and tq.Integer or tq.Number) end";
    let caller = |kind: &str| {
        format!("local v=require('demo.provider');require('demo.declare')(v.p,v.Item,'{kind}');return true")
    };
    let entry =
        "local v=require('demo.provider');require('demo.left');require('demo.right');return v.Item";
    let mut lsp = project(
        "demo.model",
        &[
            ("demo/model.lua", entry),
            ("demo/provider.lua", provider),
            ("demo/declare.lua", declare),
            ("demo/left.lua", &caller("number")),
            ("demo/right.lua", &caller("integer")),
        ],
    );
    let first = lsp.rebuild();
    assert!(
        first["errors"]
            .to_string()
            .contains("duplicate export target.a"),
        "{first}"
    );
    let accepted = owned_name_cell(&first, "demo.left", "a");
    let result = lsp.inspect(89, json!({"cell":accepted}));
    assert_eq!(
        result["result"]["type"]["Metric"]["result"],
        json!({"Base":{"Builtin":"Number"}})
    );
    lsp.saved(
        "demo/left.lua",
        &format!("local marker=1;{}", caller("number")),
    );
    let rebuilt = lsp.rebuild();
    assert!(
        rebuilt["errors"]
            .to_string()
            .contains("duplicate export target.a"),
        "{rebuilt}"
    );
    let checked = lsp.run(&["check"]);
    assert!(!checked.status.success());
    assert!(format!(
        "{}{}",
        String::from_utf8_lossy(&checked.stdout),
        String::from_utf8_lossy(&checked.stderr)
    )
    .contains("duplicate export target.a"));
    assert_eq!(owned_name_cell(&lsp.report(), "demo.left", "a"), accepted);
}

#[test]
fn c3_removing_the_entry_call_retires_its_old_declarations_and_call_roots() {
    let mut lsp = returned_factory(false);
    let before = lsp.report();
    let old = module_cell(&before, "demo.model", "total");
    lsp.saved("demo/model.lua", "return require('typeql').Unit\n");
    let retired = lsp.rebuild();
    assert_eq!(retired["errors"], json!([]), "{retired}");
    let after = lsp.report();
    assert!(
        after["names"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row[2]["metadata"]["declared_by"] != "demo.model"
                || !(row[0]["value"]["kind"] == "call_output"
                    || row[1]
                        .as_str()
                        .is_some_and(|name| name.starts_with("total\0")))),
        "{after}"
    );
    assert!(lsp.inspect(91, json!({"cell":old})).is_null());
}

#[test]
fn c2_distinct_public_names_from_different_call_arguments_remain_independent() {
    let provider="local tq=require('typeql')\nlocal p=tq.namespace('target');p.Item=tq.dimension(tq.Number);return {p=p,Item=p.Item}\n";
    let declare="local tq=require('typeql')\nreturn function(p,Item,name,kind) local out=assert(io.open('declare-executions','ab'));out:write('x');out:close();return Item.with_namespace(p):declare(name,kind=='integer' and tq.Integer or tq.Number) end\n";
    let caller = |name: &str, kind: &str| {
        format!("local v=require('demo.provider')\nrequire('demo.declare')(v.p,v.Item,'{name}','{kind}')\nreturn true\n")
    };
    let entry="local tq=require('typeql')\nlocal v=require('demo.provider')\nrequire('demo.left')\nrequire('demo.right')\nreturn v.Item\n";
    let mut lsp = project(
        "demo.model",
        &[
            ("demo/model.lua", entry),
            ("demo/provider.lua", provider),
            ("demo/declare.lua", declare),
            ("demo/left.lua", &caller("lefta", "number")),
            ("demo/right.lua", &caller("righta", "integer")),
        ],
    );
    assert_clean_rebuild(&lsp);
    let before = lsp.report();
    let left = owned_name_cell(&before, "demo.left", "lefta");
    let right = owned_name_cell(&before, "demo.right", "righta");
    assert_ne!(left, right);
    let number = lsp.inspect(92, json!({"cell":left}))["result"]["type_hash"].clone();
    let integer = lsp.inspect(93, json!({"cell":right}))["result"]["type_hash"].clone();
    assert_ne!(number, integer);
    lsp.saved(
        "demo/left.lua",
        &format!("local marker=1;{}", caller("lefta", "number")),
    );
    assert_clean_rebuild(&lsp);
    let after = lsp.report();
    assert_eq!(owned_name_cell(&after, "demo.left", "lefta"), left);
    assert_eq!(owned_name_cell(&after, "demo.right", "righta"), right);
    assert_eq!(
        fs::read(lsp.root.join("declare-executions")).unwrap(),
        b"xx"
    );
}

#[test]
fn c2_created_declarations_recreate_the_canonical_cell_when_code_reverts() {
    let provider="local tq=require('typeql')\nlocal p=tq.namespace('target');p.Item=tq.dimension(tq.Number);return {p=p,Item=p.Item}\n";
    let declare="local tq=require('typeql')\nreturn function(p,Item) local out=assert(io.open('code-executions','ab'));out:write('x');out:close();return Item.with_namespace(p):declare('a',tq.Number) end\n";
    let caller =
        "local v=require('demo.provider')\nrequire('demo.declare')(v.p,v.Item)\nreturn true\n";
    let entry = "local v=require('demo.provider')\nrequire('demo.caller')\nreturn v.Item\n";
    let mut lsp = project(
        "demo.model",
        &[
            ("demo/model.lua", entry),
            ("demo/provider.lua", provider),
            ("demo/declare.lua", declare),
            ("demo/caller.lua", caller),
        ],
    );
    assert_clean_rebuild(&lsp);
    let first = owned_name_cell(&lsp.report(), "demo.caller", "a");
    let number = lsp.inspect(194, json!({"cell":first}))["result"]["type_hash"].clone();
    lsp.saved(
        "demo/declare.lua",
        &declare.replace("'a',tq.Number", "'a',tq.Integer"),
    );
    assert_clean_rebuild(&lsp);
    let integer = owned_name_cell(&lsp.report(), "demo.caller", "a");
    assert_ne!(integer, first);
    assert_ne!(
        lsp.inspect(195, json!({"cell":integer}))["result"]["type_hash"],
        number
    );
    assert!(lsp.inspect(196, json!({"cell":first})).is_null());
    lsp.saved("demo/declare.lua", declare);
    assert_clean_rebuild(&lsp);
    let restored = owned_name_cell(&lsp.report(), "demo.caller", "a");
    assert_eq!(restored, first);
    assert_eq!(
        lsp.inspect(197, json!({"cell":restored}))["result"]["type_hash"],
        number
    );
    assert_eq!(fs::read(lsp.root.join("code-executions")).unwrap(), b"xxx");
}

#[test]
fn c2_cold_literal_branches_have_completed_number_metric_results() {
    let mut results = Vec::new();
    for branch in [1, 2] {
        let source=format!("local tq=require('typeql')\nlocal ns=tq.namespace('target');ns.Output=tq.dimension(tq.Number);ns.Output.with_namespace(ns).seen={branch};return ns.Output\n");
        let mut lsp = project("demo.model", &[("demo/model.lua", &source)]);
        assert_clean_rebuild(&lsp);
        let seen = owned_name_cell(&lsp.report(), "demo.model", "seen");
        let result = lsp.inspect(200 + branch, json!({"cell":seen}))["result"].clone();
        results.push((branch, result));
    }
    for (branch, result) in &results {
        assert!(result["value"].get("Metric").is_some(),"cold branch{branch} must produce a completed Metric, not a latent error; both fresh results: {results:?}");
        assert_eq!(
            result["type"]["Metric"]["result"],
            json!({"Base":{"Builtin":"Number"}})
        );
    }
}

// ---- C.5, C.6 and D (step 4 API) ----

const PEOPLE: &str = "local tq=require('typeql')\nlocal core=tq.namespace 'core'\ncore.Human=tq.dimension(tq.Number)\ncore.Bot=tq.dimension(tq.Number)\ncore.User=core.Human|core.Bot\ncore.Anyone=core.Human|core.Bot\ncore.name=tq.metric(core.User,tq.String)\ncore.id=tq.metric(core.User,tq.Number,{inverse=true})\n";

#[test]
#[ignore = "step 6"]
fn c5_bases_are_nominal_and_structural_formulas_share_one_cell() {
    let mut lsp = project("people", &[("people.lua", PEOPLE)]);
    lsp.rebuild();
    let core = lsp.inspect(2, json!({"namespace":"core"}));
    let first = |name: &str| core[name][0].clone();
    assert_ne!(
        first("Human")["cell"],
        first("Bot")["cell"],
        "same carrier, distinct bases"
    );
    let (human, bot) = (
        lsp.inspect(3, json!({"cell":first("Human")["cell"]})),
        lsp.inspect(4, json!({"cell":first("Bot")["cell"]})),
    );
    assert_ne!(human["result"]["type_hash"], bot["result"]["type_hash"]);
    assert_eq!(
        first("User")["cell"],
        first("Anyone")["cell"],
        "structural union"
    );
}

#[test]
fn c6_physical_binding_changes_sql_but_creates_no_logical_cells() {
    let people="local tq=require('typeql');local core=tq.namespace('core');core.User=tq.dimension(tq.Number);local user=core.User.with_namespace(core);user:declare('id',tq.Number,{inverse=true});user:declare('name',tq.String);return core.User";
    let storage = |column: &str| {
        format!("local tq=require('typeql');local User=require('people');local core=tq.namespace('core');local user=User.with_namespace(core);local view=tq.file_namespace('stored');local out=User.with_namespace(view);out.{column}=user.id;out.name=user.name;local source=out:materialized_as{{database='main',table='users'}};local decoded=tq.file_namespace('decoded');User.with_namespace(core):from(source,function(read) local raw=read.with_namespace(source.columns);local out=read.with_namespace(decoded);out.id=raw.{column};out.name=raw.name;return out end,{{identity='id'}});return true")
    };
    let entry="local tq=require('typeql');local User=require('people');require('storage');return User.with_namespace(tq.namespace('core'):only{'name'})";
    let mut lsp = project(
        "main",
        &[
            ("main.lua", entry),
            ("people.lua", people),
            ("storage.lua", &storage("user_id")),
        ],
    );
    let before = lsp.run(&["sql"]);
    assert!(
        before.status.success(),
        "{}",
        String::from_utf8_lossy(&before.stderr)
    );
    let logical = |report: &Value| {
        report["cells"]
            .as_object()
            .unwrap()
            .values()
            .flat_map(|members| members.as_object().unwrap().iter())
            .filter(|(key, _)| key.starts_with("core::"))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let cells = logical(&lsp.report());
    assert!(!cells.is_empty());
    lsp.saved("storage.lua", &storage("account_id"));
    let after = lsp.run(&["sql"]);
    assert!(
        after.status.success(),
        "{}",
        String::from_utf8_lossy(&after.stderr)
    );
    // Typed implementation columns may change; no logical declaration changes.
    // The direct canonical-row unit also asserts exactly zero cell creations.
    assert_eq!(logical(&lsp.report()), cells);
    assert_ne!(before.stdout, after.stdout);
    assert!(String::from_utf8_lossy(&after.stdout).contains("ACCOUNT_ID"));
}

// D.7 is active on target declarations in declarations_api::d7_*; bulk examples are 4.4.

#[test]
fn c4_saved_unary_type_error_keeps_its_cause_and_repairs_without_consumer_lua() {
    assert_saved_scalar_type_error("-i.a", "unary - is not available");
}

fn assert_saved_scalar_type_error(expression: &str, cause_fragment: &str) {
    let provider="local tq=require('typeql')\nlocal p=tq.namespace('target');tq.set_default_namespace(p);tq.use(p)\np.Item=tq.dimension(tq.Number);local Item=p.Item\nItem:declare('a',tq.Number)\nreturn {namespace=p,Item=Item}\n";
    let consumer=format!("local tq=require('typeql')\nlocal ns=tq.use('target');tq.set_default_namespace(ns)\nlocal Item=ns.Item;local i=Item\nlocal out=assert(io.open('consumer-executions','ab'));out:write('x');out:close()\nItem.total={expression}\nItem.uses=i.total+1\nreturn true\n");
    let entry =
        "local provider=require('demo.provider')\nrequire('demo.consumer')\nreturn provider.Item\n";
    let mut lsp = project(
        "demo.model",
        &[
            ("demo/model.lua", entry),
            ("demo/provider.lua", provider),
            ("demo/consumer.lua", &consumer),
        ],
    );
    assert_clean_rebuild(&lsp);
    let executions = fs::read(lsp.root.join("consumer-executions")).unwrap();
    lsp.saved(
        "demo/provider.lua",
        &provider.replace("'a',tq.Number", "'a',tq.String"),
    );
    let failed = lsp.rebuild();
    assert!(!failed["errors"].as_array().unwrap().is_empty(), "{failed}");
    assert_eq!(lsp.report()["attempt"]["modules"], json!(["demo.provider"]));
    let total = module_cell(&lsp.report(), "demo.consumer", "total");
    let total = lsp.inspect(225, json!({"cell":total}));
    let cause = &total["result"]["value"]["Error"]["message"];
    assert!(
        cause
            .as_str()
            .is_some_and(|cause| cause.contains(cause_fragment)),
        "{total}"
    );
    let body = lsp.inspect(230, json!({"cell":total["formula"]["inputs"][1]["Cell"]}));
    assert_eq!(
        body["formula"]["operation"],
        if expression.starts_with('-') {
            "unary"
        } else {
            "call"
        },
        "Invalid must preserve the original operation formula: {body}"
    );
    assert_eq!(&body["result"]["value"]["Error"]["message"], cause);
    let uses = module_cell(&lsp.report(), "demo.consumer", "uses");
    let uses = lsp.inspect(226, json!({"cell":uses}));
    assert_eq!(
        &uses["result"]["value"]["Error"]["message"], cause,
        "dependent must preserve primary cause"
    );
    assert_cli_model_error(&lsp, cause.as_str().unwrap());
    let errors = lsp.inspect(227, json!({"module":"demo.consumer"}));
    assert!(!errors.as_object().unwrap().is_empty());
    let old_errors = errors
        .as_object()
        .unwrap()
        .values()
        .flat_map(|v| v.as_array().unwrap())
        .map(|v| v["cell"].clone())
        .collect::<Vec<_>>();
    lsp.saved(
        "demo/provider.lua",
        &provider.replace("'a',tq.Number", "'a',tq.Integer"),
    );
    assert_clean_rebuild(&lsp);
    assert_eq!(lsp.report()["attempt"]["modules"], json!(["demo.provider"]));
    assert_eq!(
        fs::read(lsp.root.join("consumer-executions")).unwrap(),
        executions
    );
    assert!(lsp
        .inspect(228, json!({"module":"demo.consumer"}))
        .as_object()
        .unwrap()
        .is_empty());
    for cell in old_errors {
        assert!(lsp.inspect(229, json!({"cell":cell})).is_null());
    }
}

#[test]
fn c2_coalesce_provider_only_nullable_type_change_replaces_consumer_type_and_plan() {
    assert_coalesce_provider_type_change("i.a:coalesce(i.fallback)");
}

#[test]
#[ignore = "step 6: Integer | {0:Number} canonical normalization"]
fn c2_coalesce_literal_fallback_has_the_canonical_integer_result() {
    assert_coalesce_provider_type_change("i.a:coalesce(0)");
}

fn assert_coalesce_provider_type_change(expression: &str) {
    assert_saved_provider_type_change(expression, "coalesce");
}

#[test]
fn c2_conditionals_provider_only_nullable_type_change_replaces_consumer_type_and_plan() {
    for expression in ["i.a:is_not():choose(i.a,i.fallback)"] {
        assert_saved_provider_type_change(expression, "case");
    }
}

fn assert_saved_provider_type_change(expression: &str, plan_tag: &str) {
    let provider="local tq=require('typeql')\nlocal p=tq.namespace('target');tq.set_default_namespace(p);tq.use(p)\np.Item=tq.dimension(tq.Number);local Item=p.Item\nItem:declare('a',tq.Number|nil)\nItem:declare('fallback',tq.Integer)\nreturn {namespace=p,Item=Item}\n";
    let consumer=format!("local tq=require('typeql')\nlocal ns=tq.use('target');tq.set_default_namespace(ns)\nlocal Item=ns.Item;local i=Item\nlocal out=assert(io.open('consumer-executions','ab'));out:write('x');out:close()\nItem.total={expression}\nreturn true\n");
    let entry =
        "local provider=require('demo.provider')\nrequire('demo.consumer')\nreturn provider.Item\n";
    let mut lsp = project(
        "demo.model",
        &[
            ("demo/model.lua", entry),
            ("demo/provider.lua", provider),
            ("demo/consumer.lua", &consumer),
        ],
    );
    assert_clean_rebuild(&lsp);
    let executions = fs::read(lsp.root.join("consumer-executions")).unwrap();
    let old = module_cell(&lsp.report(), "demo.consumer", "total");
    let original = lsp.inspect(231, json!({"cell":old}));
    lsp.saved(
        "demo/provider.lua",
        &provider.replace("'a',tq.Number|nil", "'a',tq.Integer|nil"),
    );
    assert_clean_rebuild(&lsp);
    let after = lsp.report();
    assert_eq!(after["attempt"]["modules"], json!(["demo.provider"]));
    assert_eq!(
        fs::read(lsp.root.join("consumer-executions")).unwrap(),
        executions
    );
    let new = module_cell(&after, "demo.consumer", "total");
    assert_ne!(old, new);
    let changed = lsp.inspect(232, json!({"cell":new}));
    assert_ne!(
        changed["result"]["type_hash"],
        original["result"]["type_hash"]
    );
    let integer = lsp.inspect(233, json!({"namespace":"@sdk","name":"Integer"}));
    let integer = lsp.inspect(234, json!({"cell":integer[0]["cell"]}));
    assert_eq!(
        changed["result"]["type"]["Metric"]["result"],
        integer["result"]["type"]["Set"]
    );
    let body = lsp.inspect(235, json!({"cell":changed["formula"]["inputs"][1]["Cell"]}));
    assert_eq!(
        body["result"]["value"]["Metric"]["expression"]["Node"]["tag"],
        plan_tag
    );
    assert_ne!(
        changed["formula"]["inputs"][1],
        original["formula"]["inputs"][1]
    );
}

#[test]
fn c2_saved_products_recompute_without_consumer_lua() {
    for (expression, pair, tag) in [
        ("tq.tuple(i.a,i.fallback)", false, "call"),
        ("tq.tuple{amount=i.a,flag=false,note=''}", false, "call"),
        ("tq.pair(i.a,i.fallback)", true, "pair"),
        (
            "(function() local amount=i.a; return tq.tuple(amount,i.fallback) end)()",
            false,
            "call",
        ),
        (
            "(function() local tuple=tq.tuple; return tuple(i.a,i.fallback) end)()",
            false,
            "call",
        ),
    ] {
        let provider="local tq=require('typeql')\nlocal p=tq.namespace('target');tq.set_default_namespace(p);tq.use(p)\np.Item=tq.dimension(tq.Number);local Item=p.Item\nItem:declare('a',tq.Number|nil)\nItem:declare('fallback',tq.Integer)\nreturn {namespace=p,Item=Item}\n";
        let consumer=format!("local tq=require('typeql')\nlocal ns=tq.use('target');tq.set_default_namespace(ns)\nlocal out=assert(io.open('consumer-executions','ab'));out:write('x');out:close()\nlocal i=ns.Item;ns.Item.total={expression}\nreturn true\n");
        let entry="local provider=require('demo.provider')\nrequire('demo.consumer')\nreturn provider.Item\n";
        let mut lsp = project(
            "demo.model",
            &[
                ("demo/model.lua", entry),
                ("demo/provider.lua", provider),
                ("demo/consumer.lua", &consumer),
            ],
        );
        assert_clean_rebuild(&lsp);
        let executions = fs::read(lsp.root.join("consumer-executions")).unwrap();
        let old = module_cell(&lsp.report(), "demo.consumer", "total");
        let original = lsp.inspect(270, json!({"cell":old}));
        let body = lsp.inspect(
            271,
            json!({"cell":original["formula"]["inputs"][1]["Cell"]}),
        );
        assert_eq!(body["formula"]["operation"], "product");
        assert_eq!(body["formula"]["literals"]["pair"], pair);
        assert_eq!(
            body["result"]["value"]["Metric"]["expression"]["Node"]["tag"],
            tag
        );
        let domain = body["result"]["type"]["Metric"]["domain"].clone();
        lsp.saved(
            "demo/provider.lua",
            &provider.replace("'a',tq.Number|nil", "'a',tq.Integer|nil"),
        );
        assert_clean_rebuild(&lsp);
        let after = lsp.report();
        assert_eq!(after["attempt"]["modules"], json!(["demo.provider"]));
        assert_eq!(
            fs::read(lsp.root.join("consumer-executions")).unwrap(),
            executions
        );
        let new = module_cell(&after, "demo.consumer", "total");
        assert_ne!(old, new);
        let changed = lsp.inspect(272, json!({"cell":new}));
        assert_ne!(
            changed["result"]["type_hash"],
            original["result"]["type_hash"]
        );
        let next = lsp.inspect(273, json!({"cell":changed["formula"]["inputs"][1]["Cell"]}));
        assert_eq!(next["result"]["type"]["Metric"]["domain"], domain);
        assert_eq!(next["formula"]["operation"], "product");
        assert_eq!(next["formula"]["literals"]["pair"], pair);
        assert_eq!(
            next["result"]["value"]["Metric"]["expression"]["Node"]["tag"],
            tag
        );
        assert_ne!(
            changed["formula"]["inputs"][1],
            original["formula"]["inputs"][1]
        );
    }
}

#[test]
fn c4_saved_products_preserve_original_errors_and_repair_independently_without_lua() {
    let provider="local tq=require('typeql')\nlocal p=tq.namespace('target');tq.set_default_namespace(p);tq.use(p)\np.Item=tq.dimension(tq.Number);local Item=p.Item\nItem:declare('a',tq.Number)\nItem:declare('b',tq.Number)\nreturn {namespace=p,Item=Item}\n";
    let consumer="local tq=require('typeql')\nlocal ns=tq.use('target');tq.set_default_namespace(ns)\nlocal Item=ns.Item;local i=Item\nlocal out=assert(io.open('consumer-executions','ab'));out:write('x');out:close()\nItem.total=tq.tuple(i.a+1,0)\nItem.independent=tq.tuple(-i.b,0)\nItem.uses=tq.tuple(i.total,1)\nreturn true\n";
    let entry =
        "local provider=require('demo.provider')\nrequire('demo.consumer')\nreturn provider.Item\n";
    let mut lsp = project(
        "demo.model",
        &[
            ("demo/model.lua", entry),
            ("demo/provider.lua", provider),
            ("demo/consumer.lua", consumer),
        ],
    );
    assert_clean_rebuild(&lsp);
    let executions = fs::read(lsp.root.join("consumer-executions")).unwrap();
    let broken = provider
        .replace("'a',tq.Number", "'a',tq.String")
        .replace("'b',tq.Number", "'b',tq.String");
    lsp.saved("demo/provider.lua", &broken);
    let failed = lsp.rebuild();
    assert!(!failed["errors"].as_array().unwrap().is_empty());
    let report = lsp.report();
    assert_eq!(report["attempt"]["modules"], json!(["demo.provider"]));
    let total = lsp.inspect(
        280,
        json!({"cell":module_cell(&report,"demo.consumer","total")}),
    );
    let cause = total["result"]["value"]["Error"]["message"].clone();
    assert!(
        cause
            .as_str()
            .is_some_and(|cause| cause.contains("literal type")),
        "{total}"
    );
    let body = lsp.inspect(281, json!({"cell":total["formula"]["inputs"][1]["Cell"]}));
    assert_eq!(body["formula"]["operation"], "product");
    assert_eq!(body["result"]["value"]["Error"]["message"], cause);
    let primary = lsp.inspect(287, json!({"cell":body["formula"]["inputs"][0]["Cell"]}));
    assert_eq!(primary["formula"]["operation"], "binary");
    assert_eq!(
        primary["result"]["value"]["Error"]["message"], cause,
        "product must retain the original operand error"
    );
    let uses = lsp.inspect(
        282,
        json!({"cell":module_cell(&report,"demo.consumer","uses")}),
    );
    assert_eq!(uses["result"]["value"]["Error"]["message"], cause);
    assert_cli_model_error(&lsp, cause.as_str().unwrap());
    let independent = lsp.inspect(
        283,
        json!({"cell":module_cell(&report,"demo.consumer","independent")}),
    );
    let remaining = independent["result"]["value"]["Error"]["message"].clone();
    assert_ne!(
        remaining, cause,
        "independent errors must keep distinct causes"
    );
    lsp.saved(
        "demo/provider.lua",
        &broken.replace("'a',tq.String", "'a',tq.Integer"),
    );
    let partial = lsp.rebuild();
    assert!(!partial["errors"].as_array().unwrap().is_empty());
    let report = lsp.report();
    assert_eq!(report["attempt"]["modules"], json!(["demo.provider"]));
    for name in ["total", "uses"] {
        let result = lsp.inspect(
            284,
            json!({"cell":module_cell(&report,"demo.consumer",name)}),
        );
        assert!(result["result"]["value"]["Metric"].is_object(), "{result}");
    }
    let independent = lsp.inspect(
        285,
        json!({"cell":module_cell(&report,"demo.consumer","independent")}),
    );
    assert_eq!(
        independent["result"]["value"]["Error"]["message"],
        remaining
    );
    lsp.saved(
        "demo/provider.lua",
        &provider
            .replace("'a',tq.Number", "'a',tq.Integer")
            .replace("'b',tq.Number", "'b',tq.Integer"),
    );
    assert_clean_rebuild(&lsp);
    assert_eq!(
        fs::read(lsp.root.join("consumer-executions")).unwrap(),
        executions
    );
    assert!(lsp
        .inspect(286, json!({"module":"demo.consumer"}))
        .as_object()
        .unwrap()
        .is_empty());
}

// Barrier origin is the declaration, not its Name's publication owner.
