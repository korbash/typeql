//! Acceptance tests of docs/migration-plan.md §2.C and §2.D, written black-box
//! against the target behaviour (architecture §3, semantics §7). Each is enabled
//! by the step named in its `ignore`. C.1-4 use the model API of step 2; C.5,
//! C.6 and D use the step 4 API (`tq.namespace`, `tq.use`, no `project`).
//! Target-only observation goes through the LSP request `typeql/inspect`, which
//! waits for the rebuild like any request. Implemented (step 2a):
//! `{"namespace":ns}` -> `{name: [candidate]}` and `{"namespace":ns,"name":n}` ->
//! `[candidate]`, where candidate = `{"cell": id, "location": {path, line},
//! "declared_by": module, "message": error text or null}`. Errors live in
//! `@error/<module>`. Planned: `{"cell":id}` -> `{"formula","result","refcount",
//! "users"}` or null (C.3); `domain` in candidates (step 4);
//! `{"access":{path,line,character}}` -> the candidate recorded by execution
//! for that `x.name` (D.7).
include!("support/saved_lsp.rs");

fn assert_clean_rebuild(lsp: &Lsp) {
    let report=lsp.rebuild();assert!(report["errors"].as_array().unwrap().is_empty(),"{report}");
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
    fn errors(&self) -> String {
        self.rebuild()["errors"].to_string()
    }
    /// Line (0-based) of the declaration that `textDocument/definition` selects.
    fn definition(&mut self, id: i64, path: &str, line: usize, character: usize) -> Option<u64> {
        let uri = file_uri(&self.root.join(path));
        self.send(json!({"id":id,"method":"textDocument/definition","params":{"textDocument":{"uri":uri},"position":{"line":line,"character":character}}}));
        let reply = self.response(id);
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"]["range"]["start"]["line"].as_u64()
    }
    fn run(&self, args: &[&str]) -> std::process::Output {
        Command::new(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/release/typeql-lsp"),
        )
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
/// Position (0-based line, character) of the first `needle` in `source`.
fn at(source: &str, needle: &str) -> (usize, usize) {
    let offset = source
        .find(needle)
        .unwrap_or_else(|| panic!("missing {needle}"));
    let prefix = &source[..offset];
    (
        prefix.matches('\n').count(),
        offset - prefix.rfind('\n').map_or(0, |n| n + 1),
    )
}
fn line_of(source: &str, needle: &str) -> u64 {
    at(source, needle).0 as u64
}

// ---- C. Graph (current model API at step 2) ----

const ITEMS: &str = "local tq=require('typeql')\nreturn function()\nlocal p=tq.project()\nlocal Item=p:dimension('Item',tq.Number)\nlocal a=p:metric(Item,'a',tq.Number)\nlocal b=p:metric(Item,'b',tq.Number)\nlocal total=p:metric(Item,'total',tq.Number,function(i) return i.a+i.b end)\nreturn {project=p,Item=Item}\nend\n";
fn items(source: &str) -> Lsp {
    let lsp = project("demo.model", &[("demo/model.lua", source)]);
    lsp.rebuild();
    lsp
}
fn cell(report: &Value, name: &str) -> Value {
    let cells = report["cells"]["demo.model"].as_object().unwrap();
    let (_, id) = cells
        .iter()
        .find(|(key, _)| key.ends_with(&format!("::{name}")))
        .unwrap_or_else(|| panic!("no cell named {name}: {report}"));
    id.clone()
}

#[test]
fn c1_cell_ids_are_stable_across_runs_and_positions() {
    let mut first = items(ITEMS);
    let mut second = items(&format!("\n\n-- moved\n\n{ITEMS}"));
    let (one, two) = (first.report(), second.report());
    for name in ["Item", "a", "b", "total"] {
        assert_eq!(cell(&one, name), cell(&two, name), "{name}");
    }
}

#[test]
fn c2_changed_input_gives_a_new_dependent_cell_without_its_text_changing() {
    let mut lsp = items(ITEMS);
    let before = lsp.report();
    lsp.saved(
        "demo/model.lua",
        &ITEMS.replace("'a',tq.Number", "'a',tq.Integer"),
    );
    lsp.rebuild();
    let after = lsp.report();
    assert_ne!(cell(&before, "a"), cell(&after, "a"));
    assert_ne!(cell(&before, "total"), cell(&after, "total"));
    assert_eq!(cell(&before, "b"), cell(&after, "b"));
}

#[test]
fn c3_cells_without_users_are_deleted_with_their_refcount() {
    let mut lsp = items(ITEMS);
    let total = cell(&lsp.report(), "total");
    assert!(lsp.inspect(2, json!({"cell":total}))["refcount"].as_u64() > Some(0));
    lsp.saved(
        "demo/model.lua",
        &ITEMS.replace(
            "local total=p:metric(Item,'total',tq.Number,function(i) return i.a+i.b end)\n",
            "",
        ),
    );
    let report = lsp.rebuild();
    assert!(
        report["attempt"]["deleted_cells"].as_u64() > Some(0),
        "{report}"
    );
    assert!(lsp.inspect(3, json!({"cell":total})).is_null());
}

#[test]
fn c4_fixed_errors_disappear_and_dependents_report_the_original_cause() {
    let broken = ITEMS.replace("return i.a+i.b", "return i.a+i.missing_metric").replace(
        "return {project",
        "local uses=p:metric(Item,'uses',tq.Number,function(i) return i.total*2 end)\nreturn {project",
    );
    let mut lsp = items(&broken);
    let errors = lsp.inspect(2, json!({"namespace":"@error/demo.model"}));
    let text = errors.to_string();
    assert!(text.contains("missing_metric"), "{text}");
    let causes = errors.as_object().unwrap();
    assert!(
        causes.len() >= 2,
        "both the rejected declaration and its dependent must report errors: {errors}"
    );
    let original = causes.values().next().unwrap()[0]["message"]
        .as_str()
        .unwrap()
        .to_owned();
    for candidates in causes.values() {
        for candidate in candidates.as_array().unwrap() {
            assert_eq!(
                candidate["message"], original,
                "dependent changed the original cause"
            );
            assert_eq!(candidate["declared_by"], "demo.model");
        }
    }
    let name = causes.keys().next().unwrap().clone();
    assert_eq!(
        lsp.inspect(4, json!({"namespace":"@error/demo.model","name":name})),
        errors[&name]
    );
    lsp.saved("demo/model.lua", &broken.replace("i.missing_metric", "i.b"));
    lsp.rebuild();
    let errors = lsp.inspect(3, json!({"namespace":"@error/demo.model"}));
    assert!(errors.as_object().is_none_or(|e| e.is_empty()), "{errors}");
}

#[test]
fn c4_unsupported_operation_rolls_back_without_publishing_a_model_error() {
    assert_engine_failure_rolls_back(cross_module_graph(false),"demo/consumer.lua","i.a+1","i.a:map({[0]=1},{default=0})");
}

#[test]
fn c4_unsupported_model_factory_rolls_back_without_publishing_a_model_error() {
    assert_engine_failure_rolls_back(items(ITEMS),"demo/model.lua","i.a+i.b","i.a:map({[0]=1},{default=0})");
}

// Mapping is still unported. Preserve transactional
// rollback and pending retry when replacing this reachable engine failure.
fn assert_engine_failure_rolls_back(mut lsp:Lsp,path:&str,original:&str,unsupported:&str) {
    let before=lsp.report();
    let source=fs::read_to_string(lsp.root.join(path)).unwrap();
    lsp.saved(path,&source.replace(original,unsupported));
    let failed=lsp.run(&["rebuild"]);
    assert!(!failed.status.success(),"unsupported evaluator must fail rebuild: {}",String::from_utf8_lossy(&failed.stdout));
    let report=lsp.report();
    assert_eq!(report["revision"],before["revision"],"engine failure must roll back: {report}");
    assert_eq!(report["names"],before["names"],"engine failure published model error names");
    assert_eq!(report["cells"],before["cells"],"engine failure published partial cells");
    assert!(report["pending"].as_object().is_some_and(|pending|!pending.is_empty()),"failed input must stay pending: {report}");
    lsp.saved(path,&(source+"\n-- retry repaired file\n"));
    assert_clean_rebuild(&lsp);
    assert!(lsp.report()["pending"].as_object().unwrap().is_empty());
}

#[test]
fn c4_graph_only_invalid_result_is_diagnostic_and_cli_failure() {
    let mut lsp=cross_module_graph(false);
    let provider=fs::read_to_string(lsp.root.join("demo/provider.lua")).unwrap();
    lsp.saved("demo/provider.lua",&provider.replace("p:metric(Item,'a',tq.Number)\n",""));
    let rebuilt=lsp.rebuild();
    let id=module_cell(&lsp.report(),"demo.consumer","total");
    let observed=lsp.inspect(210,json!({"cell":id}));
    assert!(observed["result"]["value"]["Error"].is_string(),"{observed}");
    let errors=lsp.inspect(211,json!({"namespace":"@error/demo.consumer"}));
    assert!(errors.as_object().is_some_and(|e|!e.is_empty()),"graph-only Error was hidden: {observed}; diagnostics={errors}; rebuilt={rebuilt}");
    assert_cli_model_error(&lsp,observed["result"]["value"]["Error"].as_str().unwrap());
    lsp.saved("demo/provider.lua",&provider);
    assert_clean_rebuild(&lsp);
    assert!(lsp.run(&["check"]).status.success());
    assert!(lsp.run(&["sql","--list"]).status.success());
}

#[test]
fn c4_provider_name_repair_rebuilds_errors_without_consumer_lua() {
    let provider="local tq=require('typeql')\nlocal p=tq.project()\nlocal Item=p:dimension('Item',tq.Number)\np:metric(Item,'safe',tq.Number)\nreturn {project=p,Item=Item}\n";
    let consumer="local tq=require('typeql')\nlocal provider=require('demo.provider')\nlocal out=assert(io.open('consumer-executions','ab'));out:write('x');out:close()\nlocal p,Item=provider.project,provider.Item\np:metric(Item,'total',tq.Number,function(i) return i.missing_metric+1 end)\np:metric(Item,'uses',tq.Number,function(i) return i.total*2 end)\nreturn true\n";
    let unrelated="local tq=require('typeql')\nlocal provider=require('demo.provider')\nprovider.project:metric(provider.Item,'unrelated',tq.Number,function(i) return i.other_missing end)\nreturn true\n";
    let entry="local provider=require('demo.provider')\nrequire('demo.consumer')\nrequire('demo.unrelated')\nreturn function() return provider end\n";
    let mut lsp=project("demo.model",&[("demo/model.lua",entry),("demo/provider.lua",provider),("demo/consumer.lua",consumer),("demo/unrelated.lua",unrelated)]);
    let cold=lsp.rebuild();
    assert!(!cold["errors"].to_string().contains("not a composition"),"{cold}");
    assert_current_safe_interface(&mut lsp);
    let executions=fs::read(lsp.root.join("consumer-executions")).unwrap();
    let errors=lsp.inspect(201,json!({"namespace":"@error/demo.consumer"}));
    let old_errors=errors.as_object().unwrap().values().flat_map(|values|values.as_array().unwrap().iter().map(|value|value["cell"].clone())).collect::<Vec<_>>();
    assert!(cold["errors"].to_string().contains("missing_metric"),"{cold}");
    assert!(errors.as_object().is_some_and(|e|e.len()>=2),"{errors}");
    let mut original=None;
    for candidates in errors.as_object().unwrap().values() {
        for candidate in candidates.as_array().unwrap() {
            let message=candidate["message"].as_str().unwrap();
            assert!(message.contains("missing_metric"),"dependent must retain first cause: {errors}");
            if let Some(cause)=&original {assert_eq!(message,cause);}else{original=Some(message.to_owned());}
            let observed=lsp.inspect(202,json!({"cell":candidate["cell"]}));
            assert!(matches!(observed["formula"]["operation"].as_str(),Some("member"|"binary"|"formula")),"error must retain original evaluable operation: {observed}");
            assert!(observed["result"]["value"]["Error"].is_string(),"{observed}");
        }
    }
    let unrelated_errors=lsp.inspect(203,json!({"namespace":"@error/demo.unrelated"}));
    assert_cli_model_error(&lsp,original.as_deref().unwrap());
    let repaired=provider.replace("return {project", "p:metric(Item,'missing_metric',tq.Number)\nreturn {project");
    for (source,broken) in [(repaired.as_str(),false),(provider,true),(repaired.as_str(),false)] {
        lsp.saved("demo/provider.lua",source);
        let report=lsp.rebuild();
        assert_eq!(report["attempt"]["modules"],json!(["demo.provider"]),"{report}");
        assert_eq!(fs::read(lsp.root.join("consumer-executions")).unwrap(),executions,"unchanged consumer executed");
        let errors=lsp.inspect(204,json!({"namespace":"@error/demo.consumer"}));
        assert_eq!(errors.as_object().is_some_and(|e|!e.is_empty()),broken,"{errors}");
        assert_eq!(lsp.inspect(205,json!({"namespace":"@error/demo.unrelated"})),unrelated_errors,"skipped module errors were erased");
        assert_current_safe_interface(&mut lsp);
        if !broken {for old in &old_errors {assert!(lsp.inspect(212,json!({"cell":old})).is_null(),"repaired error cells must be collected");}}
        for name in ["total","uses"] {
            let id=module_cell(&lsp.report(),"demo.consumer",name);
            let observed=lsp.inspect(206,json!({"cell":id}));
            if broken {assert_eq!(observed["result"]["value"]["Error"],original.clone().unwrap());}
            else {assert!(observed["result"]["value"]["Metric"].is_object(),"{observed}");assert!(observed["result"]["type"]["Metric"].is_object(),"{observed}");}
        }
    }
}

fn assert_current_safe_interface(lsp:&mut Lsp) {
    let domain=module_cell(&lsp.report(),"demo.provider","Item");
    let interface=lsp.inspect(207,json!({"namespace":domain,"name":"*"}));
    let observed=lsp.inspect(208,json!({"cell":interface[0]["cell"]}));
    let members=observed["result"]["value"]["Composition"]["members"].as_array().unwrap_or_else(||panic!("a bad member must preserve the interface container: {observed}"));
    let safe=members.iter().find(|member|member[0]=="safe").unwrap_or_else(||panic!("unaffected member disappeared: {observed}"));
    let result=lsp.inspect(209,json!({"cell":safe[1]}));
    assert!(result["result"]["value"]["Metric"].is_object(),"{result}");
}

fn assert_cli_model_error(lsp:&Lsp,cause:&str) {
    for args in [vec!["check"],vec!["sql","--list"]] {
        let output=lsp.run(&args);
        let diagnostic=format!("{}{}",String::from_utf8_lossy(&output.stdout),String::from_utf8_lossy(&output.stderr));
        assert!(!output.status.success(),"{args:?} accepted a model error: {diagnostic}");
        assert!(diagnostic.contains(cause),"{args:?} must fail for the original model cause {cause}: {diagnostic}");
    }
}

// A changed provider and unchanged consumer distinguish graph propagation from
// running the consumer's Lua constructor again.
fn cross_module_graph(barrier: bool) -> Lsp {
    let provider = "local tq=require('typeql')\nlocal p=tq.project()\nlocal Item=p:dimension('Item',tq.Number)\np:metric(Item,'a',tq.Number)\nreturn {project=p,Item=Item}\n";
    let consumer = if barrier {
        "local tq=require('typeql')\nlocal provider=require('demo.provider')\nlocal p,Item=provider.project,provider.Item\nlocal observed=Item:interface()\nassert(#observed.metrics>0)\np:metric(Item,'total',tq.Number,function(i) return i.a+1 end)\nreturn true\n"
    } else {
        "local tq=require('typeql')\nlocal provider=require('demo.provider')\nlocal p,Item=provider.project,provider.Item\np:metric(Item,'total',tq.Number,function(i) return i.a+1 end)\nreturn true\n"
    };
    let entry = "local provider=require('demo.provider')\nrequire('demo.consumer')\nreturn function() return {project=provider.project,Item=provider.Item,queries={}} end\n";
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
        .unwrap_or_else(||panic!("missing module {module}: {report}"))
        .iter()
        .find(|(key, _)| key.ends_with(&format!("::{name}")))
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

fn assert_saved_basic_operation(expression: &str, returns: &str, operation: &str, expected_plan: Value) {
    let provider="local tq=require('typeql')\nlocal p=tq.project()\nlocal Item=p:dimension('Item',tq.Number)\np:metric(Item,'a',tq.Number)\nreturn {project=p,Item=Item}\n";
    let consumer=format!("local tq=require('typeql')\nlocal provider=require('demo.provider')\nlocal p,Item=provider.project,provider.Item\nlocal out=assert(io.open('consumer-executions','ab'));out:write('x');out:close()\np:metric(Item,'total',tq.{returns},function(i) return {expression} end)\nreturn true\n");
    let entry="local provider=require('demo.provider')\nrequire('demo.consumer')\nreturn function() return provider end\n";
    let mut lsp=project("demo.model",&[("demo/model.lua",entry),("demo/provider.lua",provider),("demo/consumer.lua",&consumer)]);
    assert_clean_rebuild(&lsp);
    let executions=fs::read(lsp.root.join("consumer-executions")).unwrap();
    let old=module_cell(&lsp.report(),"demo.consumer","total");
    let original=lsp.inspect(220,json!({"cell":old}));
    assert!(original["result"]["value"]["Metric"].is_object(),"{original}");
    let body=original["formula"]["inputs"][1]["Cell"].clone();
    let body=lsp.inspect(221,json!({"cell":body}));
    assert_eq!(body["formula"]["operation"],operation,"{body}");
    let expected=lsp.inspect(223,json!({"namespace":"@sdk","name":returns}));
    let expected=lsp.inspect(224,json!({"cell":expected[0]["cell"]}));
    assert_eq!(body["result"]["type"]["Metric"]["result"],expected["result"]["type"]["Set"],"exact public result type: {body}");
    let plan=&body["result"]["value"]["Metric"]["expression"]["Node"];
    for (key,value) in expected_plan.as_object().unwrap() {assert_eq!(&plan[key],value,"exact operation plan: {body}");}
    fn has_literal(plan:&Value,value:&Value)->bool {
        if plan["tag"]=="literal" && &plan["value"]==value || plan["tag"]=="null" && value.is_null() {return true;}
        match plan {Value::Array(values)=>values.iter().any(|node|has_literal(node,value)),Value::Object(values)=>values.values().any(|node|has_literal(node,value)),_=>false}
    }
    for literal in body["formula"]["literals"]["arguments"].as_array().into_iter().flatten().filter(|v|v["kind"].is_string()) {assert!(has_literal(plan,&literal["value"]),"literal changed or disappeared: {literal}; {body}");}

    change_provider(&mut lsp);
    assert_clean_rebuild(&lsp);
    let after=lsp.report();
    assert_eq!(after["attempt"]["modules"],json!(["demo.provider"]),"{after}");
    assert_eq!(fs::read(lsp.root.join("consumer-executions")).unwrap(),executions);
    let new=module_cell(&after,"demo.consumer","total");
    assert_ne!(old,new);
    let changed=lsp.inspect(222,json!({"cell":new}));
    assert!(changed["result"]["value"]["Metric"].is_object(),"{changed}");
    assert_eq!(changed["result"]["type_hash"],original["result"]["type_hash"],"changed formula retains its static type");
}

#[test]
fn c2_saved_conditionals_recompute_without_consumer_lua() {
    for expression in ["i.a:where(i.a:gt(0),i.a)","i.a:gt(0):choose(i.a,i.a)","(function() local select=i.a.where; return select(i.a,i.a:gt(0),i.a) end)()","(function() local select=i.a:gt(0).choose; return select(i.a:gt(0),i.a,i.a) end)()"] {
        assert_saved_basic_operation(expression,"Number","call",json!({"tag":"case"}));
    }
}

#[test]
fn c2_saved_coalesce_recomputes_without_consumer_lua() {
    for expression in ["i.a:coalesce(0)","(function() local fallback=i.a.coalesce; return fallback(i.a,0) end)()"] {
        assert_saved_basic_operation(expression,"Number","call",json!({"tag":"coalesce"}));
    }
}

#[test]
fn c2_saved_unary_recomputes_without_consumer_lua() {
    assert_saved_basic_operation("-i.a","Number","unary",json!({"tag":"unary","operator":"-"}));
}

#[test]
fn c2_saved_basic_calls_recompute_without_consumer_lua() {
    for (expression,returns,plan) in [
        ("i.a:floor()","Integer",json!({"tag":"call","name":"floor"})),
        ("(function() local floor=i.a.floor; return floor(i.a) end)()","Integer",json!({"tag":"call","name":"floor"})),
        ("i.a:ceil()","Integer",json!({"tag":"call","name":"ceil"})),("i.a:abs()","Number",json!({"tag":"call","name":"abs"})),
        ("i.a:round()","Integer",json!({"tag":"call","name":"round"})),("i.a:round(2)","Number",json!({"tag":"call","name":"round"})),
        ("i.a:eq(0)","Bool",json!({"tag":"compare","operator":"="})),("i.a:ne(0)","Bool",json!({"tag":"compare","operator":"<>"})),
        ("i.a:lt(0)","Bool",json!({"tag":"compare","operator":"<"})),("i.a:lte(0)","Bool",json!({"tag":"compare","operator":"<="})),
        ("i.a:gt(0)","Bool",json!({"tag":"compare","operator":">"})),("i.a:gte(0)","Bool",json!({"tag":"compare","operator":">="})),
        ("i.a:eq(0):and_(false)","Bool",json!({"tag":"boolean","operator":"AND"})),("i.a:eq(0):or_(false)","Bool",json!({"tag":"boolean","operator":"OR"})),
        ("i.a:eq(0):not_()","Bool",json!({"tag":"unary","operator":"NOT"})),
        ("i.a:is_null()","Bool",json!({"tag":"null_check","negated":false})),("i.a:is_not_null()","Bool",json!({"tag":"null_check","negated":true})),
        ("i.a:to_string():lower():upper():strip()","String",json!({"tag":"call","name":"trim"})),
        ("i.a:to_string():substring(1,2)","String",json!({"tag":"call","name":"substring"})),("i.a:to_string():contains('')","Bool",json!({"tag":"call","name":"contains"})),
        ("i.a:to_string():regexp_like('')","Bool",json!({"tag":"call","name":"regexp_like"})),("i.a:to_string():split_part(',',1)","String",json!({"tag":"call","name":"split_part"})),
        ("i.a:to_string():to_number()","Number",json!({"tag":"call","name":"to_number"})),("i.a:to_string():to_boolean()","Bool",json!({"tag":"call","name":"cast_boolean"})),
    ] {assert_saved_basic_operation(expression,returns,"call",plan);}
}
#[test]
fn c2_cross_module_descendants_rebuild_without_executing_unchanged_lua() {
    let mut lsp = cross_module_graph(false);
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
    let provider = "local tq=require('typeql')\nreturn function() local p=tq.project(); local Item=p:dimension('Item',tq.Number); p:metric(Item,'a',tq.Number); return p,Item end\n";
    let consumer = "local tq=require('typeql')\nreturn function(p,Item) local out=assert(io.open('consumer-executions','ab')); out:write('x'); out:close(); p:metric(Item,'total',tq.Number,function(i) return i.a+1 end) end\n";
    let entry = "local provider=require('demo.provider')\nlocal consumer=require('demo.consumer')\nreturn function() local p,Item=provider(); consumer(p,Item); return p end\n";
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
#[test]
fn c2_a_real_interface_barrier_reexecutes_its_user_module() {
    let mut lsp = cross_module_graph(true);
    let dimension=module_cell(&lsp.report(),"demo.provider","Item");
    let observed=lsp.inspect(95,json!({"cell":dimension}));
    let readers=observed["users"].as_array().unwrap().iter().filter_map(|user|user["Cell"].as_str().map(str::to_owned)).collect::<Vec<_>>();
    let mut selected_read=false;
    for reader in readers {
        let read=lsp.inspect(206,json!({"cell":reader}));
        selected_read |= read["formula"]["operation"]=="lookup-read" && read["users"].as_array().unwrap().iter().any(|user|user["Module"]=="demo.consumer");
    }
    assert!(selected_read,"cold barrier must subscribe its real module to the ordinary selected read result: {observed}");
    change_provider(&mut lsp);
    let rebuilt = lsp.rebuild();
    assert!(
        rebuilt["errors"].as_array().unwrap().is_empty(),
        "{rebuilt}"
    );
    let after = lsp.report();
    let modules = after["attempt"]["modules"].as_array().unwrap();
    assert!(modules.contains(&json!("demo.provider")), "{after}");
    assert!(
        modules.contains(&json!("demo.consumer")),
        "barrier reader must execute: {}",
        after["attempt"]
    );
    assert!(
        after["attempt"]["barriers"].as_u64() > Some(0),
        "fixture must perform a real barrier: {}",
        after["attempt"]
    );
}

fn returned_factory(named: bool) -> Lsp {
    let provider="local tq=require('typeql')\nreturn function() local p=tq.project(); local Item=p:dimension('Item',tq.Number); local a=p:metric(Item,'a',tq.Number); return p,Item,a end\n";
    let result = if named { "a" } else { "Item.a+1" };
    let consumer=format!("local tq=require('typeql')\nreturn function(p,Item,a) local out=assert(io.open('consumer-executions','ab'));out:write('x');out:close();return {result} end\n");
    let entry="local provider=require('demo.provider')\nlocal consumer=require('demo.consumer')\nlocal tq=require('typeql')\nreturn function() local p,Item,a=provider();local r=consumer(p,Item,a);p:metric(Item,'total',tq.Number,function(i) return r end);return p end\n";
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
            let namespace = row[0].as_str()?;
            (namespace.starts_with("@project/calls/")
                && row[2]["metadata"]["kind"]=="call-output"
                && row[2]["metadata"]["declared_by"] == "demo.model")
                .then(|| {
                    (
                        namespace.into(),
                        row[1].as_str().unwrap().into(),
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
            !input["Name"]["namespace"]
                .as_str()
                .is_some_and(|ns| ns.starts_with("@project/calls/")),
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
    let new = lsp.inspect(72, json!({"namespace":namespace,"name":name}))[0]["cell"].clone();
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
    let current = lsp.inspect(74, json!({"namespace":namespace,"name":name}))[0]["cell"].clone();
    assert!(!current.is_null());
    assert!(!lsp.inspect(75, json!({"cell":current})).is_null());
    let source=fs::read_to_string(lsp.root.join("demo/model.lua")).unwrap();
    lsp.saved("demo/model.lua",&source.replace("return function()", "return function() local marker=1;"));
    assert_clean_rebuild(&lsp);
    assert_eq!(fs::read(lsp.root.join("consumer-executions")).unwrap(),executions,"memo-only wave must decode current owned output");
    assert!(lsp.report()["attempt"]["memo_hits"].as_u64()>Some(0));
    // The returned provider Function body changed: its caller has a real code import.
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
    let total = module_cell(&report, "demo.model", "total");
    let formula = lsp.inspect(76, json!({"cell":total}))["formula"].clone();
    assert!(
        formula["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|input| input["Cell"] == selected),
        "named return must select the new a, not old selected-cell cache data: {formula}"
    );
    no_call_cache_name_inputs(&mut lsp, &total);
    assert!(consumer_cache_roots(&report).is_empty());
}


#[test]
fn c3_two_actual_callers_share_a_memo_root_until_the_last_caller_is_removed() {
    let provider="local tq=require('typeql')\nlocal p=tq.project();local Item=p:dimension('Item',tq.Number);local a=p:metric(Item,'a',tq.Number);return {p=p,Item=Item,a=a}\n";
    let factory="return function(p,Item,a) local out=assert(io.open('factory-executions','ab'));out:write('x');out:close();return Item.a+1 end\n";
    let caller=|name: &str| format!("local tq=require('typeql')\nlocal v=require('demo.provider')\nlocal r=require('demo.factory')(v.p,v.Item,v.a)\nv.p:metric(v.Item,'{name}',tq.Number,function(i) return r end)\nreturn true\n");
    let entry="local v=require('demo.provider')\nrequire('demo.left')\nrequire('demo.right')\nreturn function() return v.p end\n";
    let mut lsp=project("demo.model", &[("demo/model.lua",entry),("demo/provider.lua",provider),("demo/factory.lua",factory),("demo/left.lua",&caller("left")),("demo/right.lua",&caller("right"))]);
    assert_clean_rebuild(&lsp);
    assert_eq!(fs::read(lsp.root.join("factory-executions")).unwrap(),b"x");
    let report=lsp.report();
    let roots=report["names"].as_array().unwrap().iter().filter(|row|row[0].as_str().is_some_and(|ns|ns.starts_with("@project/calls/")) && row[2]["metadata"]["kind"]=="call-output").cloned().collect::<Vec<_>>();
    assert_eq!(roots.len(),2,"each caller owns one candidate of a shared Name: {roots:?}");
    assert_eq!(roots[0][0],roots[1][0]);
    assert_eq!(roots[0][1],roots[1][1]);
    assert_eq!(roots[0][2]["cell"],roots[1][2]["cell"]);
    let cell=roots[0][2]["cell"].clone();
    lsp.saved("demo/left.lua","return true\n");
    assert_clean_rebuild(&lsp);
    let remaining=lsp.inspect(82,json!({"namespace":roots[0][0],"name":roots[0][1]}));
    assert_eq!(remaining.as_array().unwrap().len(),1,"{remaining}");
    assert_eq!(remaining[0]["declared_by"],"demo.right");
    assert!(!lsp.inspect(83,json!({"cell":cell})).is_null());
    // Restoring unused transport aliases may mention collected historical
    // facades. Actual use must select the surviving current Name and result.
    let probe="local tq=require('typeql')\nlocal v=require('demo.provider')\nv.p:metric(v.Item,'probe',tq.Number,function(i) return i.right+1 end)\nreturn true\n";
    lsp.saved("demo/left.lua",probe);
    assert_clean_rebuild(&lsp);
    let previous_right=owned_name_cell(&lsp.report(),"demo.right","right");
    assert_probe_reads_current_right(&mut lsp,&previous_right);
    change_provider(&mut lsp);
    assert_clean_rebuild(&lsp);
    assert_eq!(lsp.report()["attempt"]["modules"],json!(["demo.provider"]));
    let current_right=owned_name_cell(&lsp.report(),"demo.right","right");
    assert_ne!(current_right,previous_right);
    assert_probe_reads_current_right(&mut lsp,&current_right);
    assert!(lsp.inspect(85,json!({"cell":cell})).is_null(),"obsolete anonymous result must be collected after provider edit");
    let current=lsp.inspect(86,json!({"namespace":roots[0][0],"name":roots[0][1]}))[0]["cell"].clone();
    assert!(!current.is_null());
    let result=lsp.inspect(87,json!({"cell":current}));
    assert!(result["result"]["value"]["Metric"].is_object(),"{result}");
    lsp.saved("demo/left.lua","return true\n");
    assert_clean_rebuild(&lsp);
    lsp.saved("demo/right.lua","return true\n");
    assert_clean_rebuild(&lsp);
    assert!(lsp.inspect(84,json!({"cell":current})).is_null(),"last caller removal must collect current anonymous output");
    assert_eq!(fs::read(lsp.root.join("factory-executions")).unwrap(),b"x");
}

fn assert_probe_reads_current_right(lsp:&mut Lsp,right:&Value) {
    let probe=owned_name_cell(&lsp.report(),"demo.left","probe");
    let probe=lsp.inspect(88,json!({"cell":probe}));
    assert!(probe["result"]["value"]["Metric"].is_object(),"{probe}");
    let body=lsp.inspect(89,json!({"cell":probe["formula"]["inputs"][1]["Cell"]}));
    let member=lsp.inspect(90,json!({"cell":body["formula"]["inputs"][0]["Cell"]}));
    assert_eq!(member["formula"]["operation"],"member");
    assert!(member["formula"]["inputs"].as_array().unwrap().iter().any(|input|input["Cell"]==*right),"actual dereference must use the current right declaration: {member}");
    assert!(member["result"]["value"]["Metric"].is_object(),"{member}");
}

#[test]
fn c2_a_factory_barrier_rereads_current_names_and_changes_its_returned_branch() {
    let provider="local tq=require('typeql')\nlocal p=tq.project();local Item=p:dimension('Item',tq.Number);local a=p:metric(Item,'a',tq.Number);local Output=p:dimension('Output',tq.Number);return {p=p,Item=Item,a=a,Output=Output}\n";
    let factory="return function(p,Item,a) local value=1;for _,entry in ipairs(Item:interface().metrics) do if entry.name=='flag' then value=2 end end;local out=assert(io.open('barrier-branches','ab'));out:write(tostring(value));out:close();return value end\n";
    let caller="local tq=require('typeql')\nlocal v=require('demo.provider')\nlocal branch=require('demo.wrapper')(v.p,v.Item,v.a)\nv.p:metric(v.Output,'branch',tq.Number,function(i) return branch end)\nreturn true\n";
    let wrapper="return function(p,Item,a) local out=assert(io.open('wrapper-executions','ab'));out:write('x');out:close();return require('demo.factory')(p,Item,a) end\n";
    let entry="local v=require('demo.provider')\nrequire('demo.caller')\nreturn function() return v.p end\n";
    let mut lsp=project("demo.model", &[("demo/model.lua",entry),("demo/provider.lua",provider),("demo/factory.lua",factory),("demo/wrapper.lua",wrapper),("demo/caller.lua",caller)]);
    assert_clean_rebuild(&lsp);
    assert_eq!(fs::read(lsp.root.join("barrier-branches")).unwrap(),b"1");
    let old=module_cell(&lsp.report(),"demo.caller","branch");
    assert_eq!(lsp.inspect(202,json!({"cell":old}))["result"]["type"]["Metric"]["result"],json!({"Base":{"Builtin":"Number"}}));
    lsp.saved("demo/provider.lua",&provider.replace("return {p=p", "p:metric(Item,'flag',tq.Number);return {p=p"));
    assert_clean_rebuild(&lsp);
    assert_eq!(fs::read(lsp.root.join("barrier-branches")).unwrap(),b"12","stable canonical Name arguments must not memoize an observed branch");
    assert_eq!(fs::read(lsp.root.join("wrapper-executions")).unwrap(),b"xx","the active outer call must also observe the inner barrier");
    let report=lsp.report();
    assert_eq!(report["attempt"]["modules"],json!(["demo.provider","demo.caller"]));
    assert!(report["attempt"]["barriers"].as_u64()>Some(0));
    let new=module_cell(&report,"demo.caller","branch");
    assert_ne!(new,old);
    assert_eq!(lsp.inspect(203,json!({"cell":new}))["result"]["type"]["Metric"]["result"],json!({"Base":{"Builtin":"Number"}}));
}


fn owned_name_cell(report: &Value, module: &str, name: &str) -> Value {
    report["names"].as_array().unwrap().iter().find(|row|row[1]==name && row[2]["metadata"]["declared_by"]==module).unwrap_or_else(||panic!("missing owned {module}.{name}: {report}"))[2]["cell"].clone()
}
#[test]
fn c2_created_declarations_keep_their_result_for_each_canonical_argument() {
    let provider="local tq=require('typeql')\nlocal p=tq.project();local Item=p:dimension('Item',tq.Number);return {p=p,Item=Item}\n";
    let declare="local tq=require('typeql')\nreturn function(p,Item,kind) local out=assert(io.open('declare-executions','ab'));out:write('x');out:close();return p:metric(Item,'a',kind=='integer' and tq.Integer or tq.Number) end\n";
    let caller=|kind: &str|format!("local v=require('demo.provider')\nrequire('demo.declare')(v.p,v.Item,'{kind}')\nlocal tq=require('typeql');local found=false;for _,e in ipairs(v.Item:interface().metrics) do if e.name=='a' then assert(not e.error);assert(require('typeql.dimensions.core').sets.equal(tq.type_of(e.metric),'{kind}'=='integer' and tq.Integer or tq.Number));found=true end end;assert(found)\nreturn true\n");
    let entry="local v=require('demo.provider')\nrequire('demo.caller')\nreturn function() return v.p end\n";
    let mut lsp=project("demo.model", &[("demo/model.lua",entry),("demo/provider.lua",provider),("demo/declare.lua",declare),("demo/caller.lua",&caller("number"))]);
    assert_clean_rebuild(&lsp);
    let first=owned_name_cell(&lsp.report(),"demo.caller","a");
    let number_type=lsp.inspect(86,json!({"cell":first}))["result"]["type_hash"].clone();
    lsp.saved("demo/caller.lua",&caller("integer"));
    assert_clean_rebuild(&lsp);
    let second=owned_name_cell(&lsp.report(),"demo.caller","a");
    assert_ne!(first,second);
    assert_ne!(number_type,lsp.inspect(87,json!({"cell":second}))["result"]["type_hash"]);
    let retired=lsp.inspect(94,json!({"cell":first}));
    assert!(retired.is_null(),"the old Number result has no remaining caller: {retired}");
    assert!(lsp.report()["names"].as_array().unwrap().iter().all(|row|row[2]["cell"]!=first),"no cache candidate may retain the old result");
    lsp.saved("demo/caller.lua",&caller("number"));
    assert_clean_rebuild(&lsp);
    let third=owned_name_cell(&lsp.report(),"demo.caller","a");
    assert_eq!(third,first,"a memo must restore the declaration produced by its own arguments");
    assert_eq!(number_type,lsp.inspect(88,json!({"cell":third}))["result"]["type_hash"]);
    assert_eq!(fs::read(lsp.root.join("declare-executions")).unwrap(),b"xxx","a collected call result executes again and recreates the same canonical cell");
}

#[test]
fn c2_same_name_and_domain_with_different_call_arguments_reports_ambiguity() {
    let provider="local tq=require('typeql')\nlocal p=tq.project();local Item=p:dimension('Item',tq.Number);return {p=p,Item=Item}\n";
    let declare="local tq=require('typeql')\nreturn function(p,Item,kind) return p:metric(Item,'a',kind=='integer' and tq.Integer or tq.Number) end\n";
    let caller=|kind: &str|format!("local v=require('demo.provider')\nrequire('demo.declare')(v.p,v.Item,'{kind}')\nreturn true\n");
    let entry="local v=require('demo.provider')\nrequire('demo.left')\nrequire('demo.right')\nreturn function() local found=false;for _,e in ipairs(v.Item:interface().metrics) do if e.name=='a' then assert(e.error and e.error:match('ambiguous'));found=true end end;assert(found);return v.p end\n";
    let mut lsp=project("demo.model", &[("demo/model.lua",entry),("demo/provider.lua",provider),("demo/declare.lua",declare),("demo/left.lua",&caller("number")),("demo/right.lua",&caller("integer"))]);
    assert_clean_rebuild(&lsp);
    let first=lsp.report();
    let left=owned_name_cell(&first,"demo.left","a");
    let right=owned_name_cell(&first,"demo.right","a");
    assert_ne!(left,right);
    let left_type=lsp.inspect(89,json!({"cell":left}))["result"]["type_hash"].clone();
    let right_type=lsp.inspect(90,json!({"cell":right}))["result"]["type_hash"].clone();
    assert_ne!(left_type,right_type);
    lsp.saved("demo/left.lua",&format!("local marker=1;{}",caller("number")));
    let rebuilt=lsp.rebuild();
    assert!(rebuilt["errors"].to_string().contains("ambiguous"),"{rebuilt}");
    let checked=lsp.run(&["check"]);
    assert!(!checked.status.success(),"conflicting live declarations must fail check");
    assert!(String::from_utf8_lossy(&checked.stdout).contains("ambiguous") || String::from_utf8_lossy(&checked.stderr).contains("ambiguous"),"check must report the actual conflict");
    let after=lsp.report();
    assert_eq!(owned_name_cell(&after,"demo.right","a"),right);
}


#[test]
fn c3_removing_the_entry_factory_retires_its_old_declarations_and_call_roots() {
    let mut lsp=returned_factory(false);
    let before=lsp.report();let old=module_cell(&before,"demo.model","total");
    lsp.saved("demo/model.lua","return require('typeql').project()\n");
    let retired=lsp.rebuild();
    assert!(retired["errors"].as_array().unwrap().iter().any(|error|error["message"].as_str().is_some_and(|message|message.contains("attempt to call a table value"))),"the removed function must report the existing entry contract: {retired}");
    let after=lsp.report();
    assert!(after["names"].as_array().unwrap().iter().all(|row|row[2]["metadata"]["declared_by"]!="demo.model" || row[2]["metadata"]["declaration_phase"]!="factory"),"{after}");
    assert!(lsp.inspect(91,json!({"cell":old})).is_null());
}

#[test]
fn c2_distinct_public_names_from_different_call_arguments_remain_independent() {
    let provider="local tq=require('typeql')\nlocal p=tq.project();local Item=p:dimension('Item',tq.Number);return {p=p,Item=Item}\n";
    let declare="local tq=require('typeql')\nreturn function(p,Item,name,kind) local out=assert(io.open('declare-executions','ab'));out:write('x');out:close();return p:metric(Item,name,kind=='integer' and tq.Integer or tq.Number) end\n";
    let caller=|name: &str,kind: &str|format!("local v=require('demo.provider')\nrequire('demo.declare')(v.p,v.Item,'{name}','{kind}')\nreturn true\n");
    let entry="local tq=require('typeql')\nlocal v=require('demo.provider')\nrequire('demo.left')\nrequire('demo.right')\nreturn function() local found={};for _,e in ipairs(v.Item:interface().metrics) do if e.name=='lefta' or e.name=='righta' then assert(not e.error);assert(require('typeql.dimensions.core').sets.equal(tq.type_of(e.metric),e.name=='lefta' and tq.Number or tq.Integer));found[e.name]=true end end;assert(found.lefta and found.righta);return v.p end\n";
    let mut lsp=project("demo.model", &[("demo/model.lua",entry),("demo/provider.lua",provider),("demo/declare.lua",declare),("demo/left.lua",&caller("lefta","number")),("demo/right.lua",&caller("righta","integer"))]);
    assert_clean_rebuild(&lsp);
    let before=lsp.report();
    let left=owned_name_cell(&before,"demo.left","lefta");
    let right=owned_name_cell(&before,"demo.right","righta");
    assert_ne!(left,right);
    let number=lsp.inspect(92,json!({"cell":left}))["result"]["type_hash"].clone();
    let integer=lsp.inspect(93,json!({"cell":right}))["result"]["type_hash"].clone();
    assert_ne!(number,integer);
    lsp.saved("demo/left.lua",&format!("local marker=1;{}",caller("lefta","number")));
    assert_clean_rebuild(&lsp);
    let after=lsp.report();
    assert_eq!(owned_name_cell(&after,"demo.left","lefta"),left);
    assert_eq!(owned_name_cell(&after,"demo.right","righta"),right);
    assert_eq!(fs::read(lsp.root.join("declare-executions")).unwrap(),b"xx");
}


#[test]
fn c2_null_metadata_and_nil_return_slots_decode_through_current_symbols() {
    let provider="local tq=require('typeql')\nlocal p=tq.project();local Item=p:dimension('Item',tq.Number);local a=p:metric(Item,'a',tq.Number);return {p=p,Item=Item,a=a}\n";
    let factory="return function(Item) for _,e in ipairs(Item:interface().metrics) do if e.name=='a' then return e.metric,nil,{metric=e.metric,flag=false},nil end end;error('missing a') end\n";
    let caller="local tq=require('typeql')\nlocal v=require('demo.provider')\nlocal values=table.pack(require('demo.factory')(v.Item));assert(values.n==4 and values[2]==nil and values[4]==nil and values[3].flag==false and values[1]==values[3].metric);assert(require('typeql.dimensions.core').sets.equal(tq.type_of(values[1]),tq.Number));v.p:metric(v.Item,'total',tq.Number,function(i) return values[1] end)\nreturn true\n";
    let entry="local v=require('demo.provider')\nrequire('demo.caller')\nreturn function() return v.p end\n";
    let lsp=project("demo.model",&[("demo/model.lua",entry),("demo/provider.lua",provider),("demo/factory.lua",factory),("demo/caller.lua",caller)]);
    assert_clean_rebuild(&lsp);
}

#[test]
fn c2_a_reader_reexecutes_when_a_different_writer_changes_its_input_later_in_the_wave() {
    let provider="local tq=require('typeql')\nlocal p=tq.project();local Input=p:dimension('Input',tq.Number);local Output=p:dimension('Output',tq.Number);p:metric(Input,'a',tq.Number);return {p=p,Input=Input,Output=Output}\n";
    let reader="local tq=require('typeql')\nlocal v=require('demo.provider')\nlocal branch=1;for _,e in ipairs(v.Input:interface().metrics) do if e.name=='flag' then branch=2 end end;local out=assert(io.open('reader-branches','ab'));out:write(tostring(branch));out:close();v.p:metric(v.Output,'seen',tq.Number,function(i) return branch end)\nreturn true\n";
    let writer="local tq=require('typeql')\nlocal v=require('demo.provider')\nv.p:metric(v.Input,'flag',tq.Number)\nreturn true\n";
    let entry="local v=require('demo.provider')\nrequire('demo.reader')\nrequire('demo.writer')\nreturn function() return v.p end\n";
    let mut lsp=project("demo.model",&[("demo/model.lua",entry),("demo/provider.lua",provider),("demo/reader.lua",reader),("demo/writer.lua",writer)]);
    assert_clean_rebuild(&lsp);
    assert_eq!(fs::read(lsp.root.join("reader-branches")).unwrap(),b"12","an already executed reader must observe the later writer in this same rebuild");
    let seen=owned_name_cell(&lsp.report(),"demo.reader","seen");
    let completed=lsp.inspect(204,json!({"cell":seen}));
    assert_eq!(completed["result"]["type"]["Metric"]["result"],json!({"Base":{"Builtin":"Number"}}));
    let body=completed["formula"]["inputs"][1]["Cell"].clone();
    let body=lsp.inspect(205,json!({"cell":body}));
    assert_eq!(body["formula"]["operation"],"literal");
    assert_eq!(body["formula"]["literals"],2,"forced re-read must publish branch2 in the immutable result");
}

#[test]
fn c2_memo_declaration_presentation_follows_saved_source_updates() {
    let provider="local tq=require('typeql')\nlocal p=tq.project();local Item=p:dimension('Item',tq.Number);return {p=p,Item=Item}\n";
    let declare="local tq=require('typeql')\nreturn function(p,Item)\nlocal out=assert(io.open('presentation-executions','ab'));out:write('x');out:close()\nreturn p:metric(Item,'a',tq.Number,{doc='old documentation'})\nend\n";
    let entry="local v=require('demo.provider')\nlocal declare=require('demo.declare')\nreturn function() declare(v.p,v.Item);local expected=4;for _,e in ipairs(v.Item:interface().metrics) do if e.name=='a' then assert(e.definition.line==expected,'current metric view presentation: '..tostring(e.definition.line)) end end;return v.p end\n";
    let mut lsp=project("demo.model", &[("demo/model.lua",entry),("demo/provider.lua",provider),("demo/declare.lua",declare)]);
    assert_clean_rebuild(&lsp);
    let before=lsp.report();let original=owned_name_cell(&before,"demo.model","a");
    let public=before["names"].as_array().unwrap().iter().find(|row|row[1]=="a" && row[2]["metadata"]["declared_by"]=="demo.model").unwrap();
    let namespace=public[0].as_str().unwrap().to_owned();
    assert_eq!(public[2]["metadata"]["doc"],"old documentation");
    let moved=format!("-- moved\n\n--- presentation comment\n{declare}");
    lsp.saved("demo/declare.lua",&moved);assert_clean_rebuild(&lsp);
    let marked=entry.replace("return function()","return function() local marker=1;").replace("expected=4","expected=7");
    lsp.saved("demo/model.lua",&marked);assert_clean_rebuild(&lsp);
    let current=lsp.inspect(192,json!({"namespace":namespace,"name":"a"}));
    assert_eq!(current[0]["cell"],original);
    assert_eq!(current[0]["location"]["line"],line_of(&moved,"return p:metric")+1,"memo hit must keep the current saved declaration position");
    assert_eq!(fs::read(lsp.root.join("presentation-executions")).unwrap(),b"x");
    lsp.saved("demo/model.lua",&marked.replace("marker=1","marker=2"));assert_clean_rebuild(&lsp);
    let twice=lsp.inspect(193,json!({"namespace":namespace,"name":"a"}));
    assert_eq!(twice[0]["location"]["line"],7,"second real memo hit must not double-map7 to10");
    for row in lsp.report()["names"].as_array().unwrap().iter().filter(|row|row[2]["cell"]==original && row[2]["metadata"]["declared_by"]=="demo.model") {
        assert_eq!(row[2]["metadata"]["definition"]["line"],7,"public and cache Names use current positions");
    }
    assert_eq!(fs::read(lsp.root.join("presentation-executions")).unwrap(),b"x");
    let updated=moved.replace("old documentation","current documentation");
    lsp.saved("demo/declare.lua",&updated);assert_clean_rebuild(&lsp);
    lsp.saved("demo/model.lua",&marked.replace("marker=1","marker=3"));assert_clean_rebuild(&lsp);
    let after=lsp.report();
    for row in after["names"].as_array().unwrap().iter().filter(|row|row[2]["metadata"]["declared_by"]=="demo.model" && (row[1]=="a" || row[2]["metadata"]["kind"]=="call-declaration" && row[2]["cell"]==original)) {
        assert_eq!(row[2]["metadata"]["doc"],"current documentation","current public and cache candidates own presentation");
    }
    assert_eq!(fs::read(lsp.root.join("presentation-executions")).unwrap(),b"xx");
}


#[test]
fn c2_created_declarations_recreate_the_canonical_cell_when_code_reverts() {
    let provider="local tq=require('typeql')\nlocal p=tq.project();local Item=p:dimension('Item',tq.Number);return {p=p,Item=Item}\n";
    let declare="local tq=require('typeql')\nreturn function(p,Item) local out=assert(io.open('code-executions','ab'));out:write('x');out:close();return p:metric(Item,'a',tq.Number) end\n";
    let caller="local v=require('demo.provider')\nrequire('demo.declare')(v.p,v.Item)\nreturn true\n";
    let entry="local v=require('demo.provider')\nrequire('demo.caller')\nreturn function() return v.p end\n";
    let mut lsp=project("demo.model",&[("demo/model.lua",entry),("demo/provider.lua",provider),("demo/declare.lua",declare),("demo/caller.lua",caller)]);
    assert_clean_rebuild(&lsp);let first=owned_name_cell(&lsp.report(),"demo.caller","a");
    let number=lsp.inspect(194,json!({"cell":first}))["result"]["type_hash"].clone();
    lsp.saved("demo/declare.lua",&declare.replace("'a',tq.Number","'a',tq.Integer"));assert_clean_rebuild(&lsp);
    let integer=owned_name_cell(&lsp.report(),"demo.caller","a");assert_ne!(integer,first);
    assert_ne!(lsp.inspect(195,json!({"cell":integer}))["result"]["type_hash"],number);
    assert!(lsp.inspect(196,json!({"cell":first})).is_null());
    lsp.saved("demo/declare.lua",declare);assert_clean_rebuild(&lsp);
    let restored=owned_name_cell(&lsp.report(),"demo.caller","a");assert_eq!(restored,first);
    assert_eq!(lsp.inspect(197,json!({"cell":restored}))["result"]["type_hash"],number);
    assert_eq!(fs::read(lsp.root.join("code-executions")).unwrap(),b"xxx");
}

#[test]
fn c2_a_live_second_caller_retains_the_number_call_during_argument_revert() {
    let provider="local tq=require('typeql')\nreturn tq.project()\n";
    let declare="local tq=require('typeql')\nreturn function(p,kind) local out=assert(io.open('retained-executions','ab'));out:write('x');out:close();local Item=p:dimension(kind,tq.Number);return p:metric(Item,'a',kind=='IntegerItem' and tq.Integer or tq.Number) end\n";
    let caller=|kind: &str|format!("local p=require('demo.provider')\nrequire('demo.declare')(p,'{kind}')\nreturn true\n");
    let entry="local p=require('demo.provider')\nrequire('demo.left')\nrequire('demo.right')\nreturn function() return p end\n";
    let mut lsp=project("demo.model",&[("demo/model.lua",entry),("demo/provider.lua",provider),("demo/declare.lua",declare),("demo/left.lua",&caller("NumberItem")),("demo/right.lua",&caller("NumberItem"))]);
    assert_clean_rebuild(&lsp);let first=owned_name_cell(&lsp.report(),"demo.right","a");
    assert_eq!(owned_name_cell(&lsp.report(),"demo.left","a"),first);
    lsp.saved("demo/left.lua",&caller("IntegerItem"));assert_clean_rebuild(&lsp);
    let integer=owned_name_cell(&lsp.report(),"demo.left","a");assert_ne!(integer,first);
    let held=lsp.inspect(198,json!({"cell":first}));
    assert!(held["users"].as_array().unwrap().iter().any(|user|user["Name"]["declared_by"]=="demo.right" && user["Name"]["key"]["namespace"].as_str().is_some_and(|ns|ns.starts_with("@project/calls/"))),"second caller must retain the actual Number cache root: {held}");
    assert_eq!(fs::read(lsp.root.join("retained-executions")).unwrap(),b"xx");
    lsp.saved("demo/left.lua",&caller("NumberItem"));assert_clean_rebuild(&lsp);
    assert_eq!(owned_name_cell(&lsp.report(),"demo.left","a"),first);
    assert_eq!(owned_name_cell(&lsp.report(),"demo.right","a"),first);
    assert!(lsp.inspect(199,json!({"cell":integer})).is_null());
    assert_eq!(fs::read(lsp.root.join("retained-executions")).unwrap(),b"xx","live Number cache must hit without a third body execution");
}


#[test]
fn c2_a_mid_module_barrier_does_not_publish_provisional_output_absence() {
    let provider="local tq=require('typeql')\nlocal p=tq.project();local Item=p:dimension('Item',tq.Number);local Input=p:dimension('Input',tq.Number)\nlocal a=p:metric(Item,'a',tq.Number)\nInput:interface()\nlocal b=p:metric(Item,'b',tq.Number)\nreturn {p=p,Item=Item,a=a,b=b}\n";
    let consumer="local tq=require('typeql')\nlocal v=require('demo.provider')\nlocal out=assert(io.open('symbolic-executions','ab'));out:write('x');out:close()\nv.p:metric(v.Item,'total',tq.Number,function(i) return i.b+1 end)\nreturn true\n";
    let entry="local v=require('demo.provider')\nrequire('demo.consumer')\nreturn function() return v.p end\n";
    let mut lsp=project("demo.model",&[("demo/model.lua",entry),("demo/provider.lua",provider),("demo/consumer.lua",consumer)]);
    assert_clean_rebuild(&lsp);let before=lsp.report();let total=owned_name_cell(&before,"demo.consumer","total");
    let executions=fs::read(lsp.root.join("symbolic-executions")).unwrap();
    lsp.saved("demo/provider.lua",&provider.replace("'a',tq.Number","'a',tq.Integer"));assert_clean_rebuild(&lsp);
    assert_eq!(owned_name_cell(&lsp.report(),"demo.consumer","total"),total,"unrelated read must not expose b's temporary absence");
    assert_eq!(fs::read(lsp.root.join("symbolic-executions")).unwrap(),executions,"pure symbolic consumer executes no Lua");
}


#[test]
fn c2_cold_literal_branches_have_completed_number_metric_results() {
    let mut results=Vec::new();
    for branch in [1,2] {
        let source=format!("local tq=require('typeql')\nreturn function() local p=tq.project();local Output=p:dimension('Output',tq.Number);p:metric(Output,'seen',tq.Number,function(i) return {branch} end);return p end\n");
        let mut lsp=project("demo.model",&[("demo/model.lua",&source)]);assert_clean_rebuild(&lsp);
        let seen=owned_name_cell(&lsp.report(),"demo.model","seen");let result=lsp.inspect(200+branch,json!({"cell":seen}))["result"].clone();
        results.push((branch,result));
    }
    for (branch,result) in &results {
        assert!(result["value"].get("Metric").is_some(),"cold branch{branch} must produce a completed Metric, not a latent error; both fresh results: {results:?}");
        assert_eq!(result["type"]["Metric"]["result"],json!({"Base":{"Builtin":"Number"}}));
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
#[ignore = "step 5"]
fn c6_physical_binding_changes_sql_but_creates_no_logical_cells() {
    let storage = |column: &str| {
        format!("local tq=require('typeql')\nlocal core=tq.namespace 'core'\nlocal Users=tq.table('users',{{{column}=core.id,name=core.name}})\ncore.User:from(Users)\ncore.rows=tq.result('rows',{{{{'name',core.User.name}}}})\n")
    };
    let entry = "require('people')\nrequire('storage')\n";
    let mut lsp = project(
        "main",
        &[
            ("main.lua", entry),
            ("people.lua", PEOPLE),
            ("storage.lua", &storage("user_id")),
        ],
    );
    let before = lsp.run(&["sql", "rows"]);
    assert!(
        before.status.success(),
        "{}",
        String::from_utf8_lossy(&before.stderr)
    );
    let cells = lsp.report()["cells"].clone();
    lsp.saved("storage.lua", &storage("account_id"));
    let after = lsp.run(&["sql", "rows"]);
    let report = lsp.report();
    assert_eq!(report["attempt"]["new_cells"], 0, "{report}");
    assert_eq!(report["cells"], cells);
    assert_ne!(before.stdout, after.stdout);
    assert!(String::from_utf8_lossy(&after.stdout).contains("account_id"));
}

#[test]
#[ignore = "step 4"]
fn d1_assignment_exports_and_unassigned_declarations_stay_local() {
    let a = "local tq=require('typeql')\nlocal core=tq.namespace 'core'\ncore.User=tq.dimension(tq.Number)\ncore.name=tq.metric(core.User,tq.String)\nlocal hidden=tq.metric(core.User,'hidden',tq.String)\nlocal own=core.User.hidden\n";
    let b = "local tq=require('typeql')\nlocal core=tq.namespace 'core'\ntq.use 'core'\nlocal n=core.User.name\nlocal h=core.User.hidden\n";
    let mut lsp = project(
        "main",
        &[
            ("main.lua", "require('a')\nrequire('b')\n"),
            ("a.lua", a),
            ("b.lua", b),
        ],
    );
    let errors = lsp.errors();
    let core = lsp.inspect(2, json!({"namespace":"core"}));
    assert!(core["name"].is_array() && core["User"].is_array(), "{core}");
    assert!(core["hidden"].is_null(), "{core}");
    assert!(
        errors.contains("hidden") && errors.contains("b.lua"),
        "{errors}"
    );
    assert!(
        !errors.contains("a.lua"),
        "a local declaration resolves in its block: {errors}"
    );
}

#[test]
#[ignore = "step 4"]
fn d2_namespaces_span_files_and_files_span_namespaces() {
    let a = "local tq=require('typeql')\nlocal core=tq.namespace 'core'\ncore.User=tq.dimension(tq.Number)\ncore.name=tq.metric(core.User,tq.String)\n";
    let b = "local tq=require('typeql')\nlocal core,finance=tq.namespace 'core',tq.namespace 'finance'\ncore.email=tq.metric(core.User,tq.String)\nfinance.ltv=tq.metric(core.User,tq.Number)\n";
    let mut lsp = project(
        "main",
        &[
            ("main.lua", "require('a')\nrequire('b')\n"),
            ("a.lua", a),
            ("b.lua", b),
        ],
    );
    assert_eq!(lsp.errors(), "[]");
    let core = lsp.inspect(2, json!({"namespace":"core"}));
    let finance = lsp.inspect(3, json!({"namespace":"finance"}));
    for name in ["User", "name", "email"] {
        assert!(core[name].is_array(), "core.{name}: {core}");
    }
    assert!(
        finance["ltv"].is_array() && finance["email"].is_null(),
        "{finance}"
    );
}

const FINANCE: &str = "local tq=require('typeql')\nlocal core,finance=tq.namespace 'core',tq.namespace 'finance'\ncore.User=tq.dimension(tq.Number)\nfinance.ltv=tq.metric(core.User,tq.Number)\nfinance.arpu=tq.metric(core.User,tq.Number)\nfinance.debug_score=tq.metric(core.User,tq.Number)\n";

#[test]
#[ignore = "step 4"]
fn d3_import_views_chains_and_explicit_reexport_without_transitivity() {
    let valid = "local tq=require('typeql')\nlocal U=tq.namespace('core').User\n\
        do tq.use('finance',{only={'ltv'}});local _=U.ltv end\n\
        do tq.use('finance',{hide={'debug_score'}});local _=U.arpu end\n\
        do tq.use('finance',{rename={ltv='lifetime_value'}});local _=U.lifetime_value end\n\
        do tq.use('finance',{prefix='fin_'});local _=U.fin_ltv end\n\
        do tq.use('finance',{suffix='_fin'});local _=U.ltv_fin end\n\
        do tq.use('finance',{map=function(n) return n:upper() end});local _=U.LTV end\n\
        do tq.use(tq.ns('finance'):only{'ltv','arpu'}:suffix'_x');local _=U.arpu_x end\n\
        local core=tq.namespace 'core'\ncore:include(tq.ns('finance'):only{'ltv'}:suffix'_fin')\n\
        do tq.use 'core';local _=U.ltv_fin end\n";
    let invalid = "local tq=require('typeql')\nlocal U=tq.namespace('core').User\n\
        do tq.use('finance',{only={'ltv'}});local _=U.arpu end\n\
        do tq.use('finance',{hide={'debug_score'}});local _=U.debug_score end\n\
        do tq.use('finance',{rename={ltv='lifetime_value'}});local _=U.ltv end\n\
        do tq.use 'reexport';local _=U.ltv end\n";
    let reexport =
        "local tq=require('typeql')\nlocal r=tq.namespace 'reexport'\nr:include(tq.ns('core'))\n";
    let lsp = project(
        "main",
        &[
            (
                "main.lua",
                "require('finance')\nrequire('valid')\nrequire('reexport')\nrequire('invalid')\n",
            ),
            ("finance.lua", FINANCE),
            ("valid.lua", valid),
            ("reexport.lua", reexport),
            ("invalid.lua", invalid),
        ],
    );
    let errors: Vec<Value> = serde_json::from_value(lsp.rebuild()["errors"].clone()).unwrap();
    assert!(
        errors.iter().all(|e| e.to_string().contains("invalid.lua")),
        "{errors:?}"
    );
    // core re-exports ltv_fin from finance; reexport includes core but not finance.
    let lines: Vec<_> = errors.iter().filter_map(|e| e["line"].as_u64()).collect();
    for line in [3, 4, 5, 6] {
        assert!(
            lines.contains(&line),
            "line {line} must not resolve: {errors:?}"
        );
    }
}

#[test]
#[ignore = "step 4"]
fn d4_imports_are_block_scoped_and_functions_see_their_definition_site() {
    let helpers = "local tq=require('typeql')\nlocal M={}\ntq.use('finance',{suffix='_fin'})\nfunction M.value(users) return users.ltv_fin end\nreturn M\n";
    let consumer = "local tq=require('typeql')\nlocal U=tq.namespace('core').User\nlocal helpers=require('helpers')\n\
        local function risky(users) tq.use('finance',{suffix='_fin'});return users.ltv_fin end\n\
        local function plain(users) return users.ltv_fin end\n\
        local ok=helpers.value(U)\nreturn {risky(U),plain(U),ok}\n";
    let mut lsp = project(
        "main",
        &[
            ("main.lua", "require('finance')\nrequire('consumer')\n"),
            ("finance.lua", FINANCE),
            ("helpers.lua", helpers),
            ("consumer.lua", consumer),
        ],
    );
    let errors: Vec<Value> = serde_json::from_value(lsp.rebuild()["errors"].clone()).unwrap();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(
        errors[0]["line"],
        line_of(consumer, "local function plain") + 1
    );
    let (line, character) = at(helpers, "ltv_fin");
    assert_eq!(
        lsp.definition(2, "helpers.lua", line, character),
        Some(line_of(FINANCE, "finance.ltv"))
    );
}

#[test]
#[ignore = "step 4"]
fn d5_selection_specificity_conflicts_and_locals_over_imports() {
    let names = "local tq=require('typeql')\nlocal core=tq.namespace 'core'\ncore.Email=tq.dimension(tq.Number)\ncore.BotUser=tq.dimension(tq.Number)\ncore.User=core.Email|core.BotUser\ncore.name=tq.metric(core.User,tq.String)\nlocal bots=tq.namespace 'bots'\nbots.name=tq.metric(core.BotUser,tq.String)\nlocal other=tq.namespace 'other'\nother.name=tq.metric(core.User,tq.String)\n";
    let consumer = "local tq=require('typeql')\nlocal core=tq.namespace 'core'\ntq.use 'core'\ntq.use 'bots'\n\
        local b=core.BotUser.name\nlocal u=core.User.name\nlocal e=(core.Email|core.BotUser).name\n\
        do local own=tq.metric(core.User,'name',tq.String);local l=core.User.name end\n\
        do tq.use 'core';tq.use 'other';local c=core.User.name end\n";
    let mut lsp = project(
        "main",
        &[
            ("main.lua", "require('names')\nrequire('consumer')\n"),
            ("names.lua", names),
            ("consumer.lua", consumer),
        ],
    );
    let errors = lsp.errors();
    let mut pick = |id, needle: &str| {
        let (line, character) = at(consumer, needle);
        lsp.definition(id, "consumer.lua", line, character + needle.len() - 4)
    };
    let (core_name, bot_name) = (line_of(names, "core.name="), line_of(names, "bots.name="));
    assert_eq!(
        pick(2, "core.BotUser.name"),
        Some(bot_name),
        "narrower domain wins"
    );
    assert_eq!(
        pick(3, "u=core.User.name"),
        Some(core_name),
        "full before partial"
    );
    assert_eq!(pick(4, "core.BotUser).name"), Some(core_name));
    assert_eq!(
        pick(5, "l=core.User.name"),
        Some(line_of(consumer, "local own")),
        "local over import"
    );
    assert!(
        errors.contains("conflict") && errors.contains("names.lua"),
        "{errors}"
    );
}

#[test]
#[ignore = "step 4"]
fn d6_a_new_metric_in_an_imported_namespace_reselects_without_running_consumers() {
    let base = "local tq=require('typeql')\nlocal core=tq.namespace 'core'\ncore.Human=tq.dimension(tq.Number)\ncore.Bot=tq.dimension(tq.Number)\ncore.User=core.Human|core.Bot\ncore.name=tq.metric(core.User,tq.String)\n";
    let consumer = "local tq=require('typeql')\nlocal core=tq.namespace 'core'\ntq.use 'core'\ntq.use 'bots'\nlocal n=core.Bot.name\n";
    // `bots` starts without `name`; the consumer already looked the key up there.
    let base =
        format!("{base}local bots=tq.namespace 'bots'\nbots.tag=tq.metric(core.Bot,tq.String)\n");
    let base = base.as_str();
    let mut lsp = project(
        "main",
        &[
            ("main.lua", "require('base')\nrequire('consumer')\n"),
            ("base.lua", base),
            ("consumer.lua", consumer),
        ],
    );
    lsp.rebuild();
    let (line, character) = at(consumer, "name\n");
    assert_eq!(
        lsp.definition(2, "consumer.lua", line, character),
        Some(line_of(base, "core.name"))
    );
    // A narrower `name` appears in another imported namespace, from a new module.
    lsp.saved("extra.lua", "local tq=require('typeql')\nlocal core=tq.namespace 'core'\nlocal bots=tq.namespace 'bots'\nbots.name=tq.metric(core.Bot,tq.String)\n");
    lsp.saved(
        "main.lua",
        "require('base')\nrequire('extra')\nrequire('consumer')\n",
    );
    let report = lsp.rebuild();
    let modules = report["attempt"]["modules"].to_string();
    assert!(
        !modules.contains("consumer"),
        "consumer module was executed: {report}"
    );
    assert_eq!(
        lsp.definition(3, "consumer.lua", line, character),
        Some(3),
        "reselected to extra.lua"
    );
}

#[test]
#[ignore = "step 4"]
fn d7_hover_and_execution_choose_the_same_candidate_in_examples() {
    let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let mut files = Vec::new();
    let mut stack = vec![sdk.join("examples")];
    while let Some(directory) = stack.pop() {
        for entry in fs::read_dir(directory).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "lua") {
                let relative = path
                    .strip_prefix(sdk.join("examples"))
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                files.push((relative, fs::read_to_string(&path).unwrap()));
            }
        }
    }
    let borrowed: Vec<_> = files
        .iter()
        .map(|(p, s)| (p.as_str(), s.as_str()))
        .collect();
    let mut lsp = project("project", &borrowed);
    assert_eq!(lsp.errors(), "[]");
    let mut id = 2;
    for (path, source) in &files {
        for (line, text) in source.lines().enumerate() {
            for (index, _) in text.match_indices('.') {
                let character = index + 1;
                if !text[character..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
                    continue;
                }
                let executed = lsp.inspect(
                    id,
                    json!({"access":{"path":path,"line":line,"character":character}}),
                );
                id += 1;
                if executed.is_null() {
                    continue; // not a model access (plain Lua table field)
                }
                let hovered = lsp.definition(id, path, line, character);
                id += 1;
                assert_eq!(
                    hovered,
                    executed["location"]["line"].as_u64().map(|l| l - 1),
                    "{path}:{}:{character}",
                    line + 1
                );
            }
        }
    }
}

#[test]
fn c4_saved_unary_type_error_keeps_its_cause_and_repairs_without_consumer_lua() {
    assert_saved_scalar_type_error("-i.a","unary - is not available");
}
#[test]
fn c4_saved_conditional_type_errors_keep_their_cause_and_repair_without_consumer_lua() {
    for expression in ["i.a:where(true,0)","i.a:is_not_null():choose(i.a,0)"] {
        assert_saved_scalar_type_error(expression,"literal type");
    }
}
#[test]
fn c4_saved_coalesce_type_error_keeps_its_cause_and_repairs_without_consumer_lua() {
    assert_saved_scalar_type_error("i.a:coalesce(0)","literal type");
}
fn assert_saved_scalar_type_error(expression:&str,cause_fragment:&str) {
    let provider="local tq=require('typeql')\nlocal p=tq.project()\nlocal Item=p:dimension('Item',tq.Number)\np:metric(Item,'a',tq.Number)\nreturn {project=p,Item=Item}\n";
    let consumer=format!("local tq=require('typeql')\nlocal provider=require('demo.provider')\nlocal p,Item=provider.project,provider.Item\nlocal out=assert(io.open('consumer-executions','ab'));out:write('x');out:close()\np:metric(Item,'total',tq.Number,function(i) return {expression} end)\np:metric(Item,'uses',tq.Number,function(i) return i.total+1 end)\nreturn true\n");
    let entry="local provider=require('demo.provider')\nrequire('demo.consumer')\nreturn function() return provider end\n";
    let mut lsp=project("demo.model",&[("demo/model.lua",entry),("demo/provider.lua",provider),("demo/consumer.lua",&consumer)]);
    assert_clean_rebuild(&lsp);let executions=fs::read(lsp.root.join("consumer-executions")).unwrap();
    lsp.saved("demo/provider.lua",&provider.replace("'a',tq.Number","'a',tq.String"));
    let failed=lsp.rebuild();assert!(!failed["errors"].as_array().unwrap().is_empty(),"{failed}");
    assert_eq!(lsp.report()["attempt"]["modules"],json!(["demo.provider"]));
    let total=module_cell(&lsp.report(),"demo.consumer","total");
    let total=lsp.inspect(225,json!({"cell":total}));let cause=&total["result"]["value"]["Error"];
    assert!(cause.as_str().is_some_and(|cause|cause.contains(cause_fragment)),"{total}");
    let body=lsp.inspect(230,json!({"cell":total["formula"]["inputs"][1]["Cell"]}));
    assert_eq!(body["formula"]["operation"],if expression.starts_with('-'){"unary"}else{"call"},"Invalid must preserve the original operation formula: {body}");
    assert_eq!(&body["result"]["value"]["Error"],cause);
    let uses=module_cell(&lsp.report(),"demo.consumer","uses");let uses=lsp.inspect(226,json!({"cell":uses}));
    assert_eq!(&uses["result"]["value"]["Error"],cause,"dependent must preserve primary cause");
    assert_cli_model_error(&lsp,cause.as_str().unwrap());
    let errors=lsp.inspect(227,json!({"namespace":"@error/demo.consumer"}));assert!(!errors.as_object().unwrap().is_empty());
    let old_errors=errors.as_object().unwrap().values().flat_map(|v|v.as_array().unwrap()).map(|v|v["cell"].clone()).collect::<Vec<_>>();
    lsp.saved("demo/provider.lua",&provider.replace("'a',tq.Number","'a',tq.Integer"));assert_clean_rebuild(&lsp);
    assert_eq!(lsp.report()["attempt"]["modules"],json!(["demo.provider"]));
    assert_eq!(fs::read(lsp.root.join("consumer-executions")).unwrap(),executions);
    assert!(lsp.inspect(228,json!({"namespace":"@error/demo.consumer"})).as_object().unwrap().is_empty());
    for cell in old_errors {assert!(lsp.inspect(229,json!({"cell":cell})).is_null());}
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

fn assert_coalesce_provider_type_change(expression:&str) {
    assert_saved_provider_type_change(expression,"coalesce");
}

#[test]
fn c2_conditionals_provider_only_nullable_type_change_replaces_consumer_type_and_plan() {
    for expression in ["i.a:where(i.a:is_not_null(),i.fallback)","i.a:is_not_null():choose(i.a,i.fallback)"] {
        assert_saved_provider_type_change(expression,"case");
    }
}

fn assert_saved_provider_type_change(expression:&str,plan_tag:&str) {
    let provider="local tq=require('typeql')\nlocal p=tq.project()\nlocal Item=p:dimension('Item',tq.Number)\np:metric(Item,'a',tq.Number|tq.Null)\np:metric(Item,'fallback',tq.Integer)\nreturn {project=p,Item=Item}\n";
    let consumer=format!("local tq=require('typeql')\nlocal provider=require('demo.provider')\nlocal p,Item=provider.project,provider.Item\nlocal out=assert(io.open('consumer-executions','ab'));out:write('x');out:close()\np:metric(Item,'total',function(i) return {expression} end)\nreturn true\n");
    let entry="local provider=require('demo.provider')\nrequire('demo.consumer')\nreturn function() return provider end\n";
    let mut lsp=project("demo.model",&[("demo/model.lua",entry),("demo/provider.lua",provider),("demo/consumer.lua",&consumer)]);
    assert_clean_rebuild(&lsp);let executions=fs::read(lsp.root.join("consumer-executions")).unwrap();
    let old=module_cell(&lsp.report(),"demo.consumer","total");let original=lsp.inspect(231,json!({"cell":old}));
    lsp.saved("demo/provider.lua",&provider.replace("'a',tq.Number|tq.Null","'a',tq.Integer|tq.Null"));assert_clean_rebuild(&lsp);
    let after=lsp.report();assert_eq!(after["attempt"]["modules"],json!(["demo.provider"]));
    assert_eq!(fs::read(lsp.root.join("consumer-executions")).unwrap(),executions);
    let new=module_cell(&after,"demo.consumer","total");assert_ne!(old,new);
    let changed=lsp.inspect(232,json!({"cell":new}));assert_ne!(changed["result"]["type_hash"],original["result"]["type_hash"]);
    let integer=lsp.inspect(233,json!({"namespace":"@sdk","name":"Integer"}));let integer=lsp.inspect(234,json!({"cell":integer[0]["cell"]}));
    assert_eq!(changed["result"]["type"]["Metric"]["result"],integer["result"]["type"]["Set"]);
    let body=lsp.inspect(235,json!({"cell":changed["formula"]["inputs"][1]["Cell"]}));
    assert_eq!(body["result"]["value"]["Metric"]["expression"]["Node"]["tag"],plan_tag);
    assert_ne!(changed["formula"]["inputs"][1],original["formula"]["inputs"][1]);
}

#[test]
fn c2_saved_products_recompute_without_consumer_lua() {
    for (expression,operation,tag) in [
        ("tq.tuple(i.a,i.fallback)","tuple","call"),
        ("tq.tuple{amount=i.a,flag=false,note=''}","tuple","call"),
        ("tq.pair(i.a,i.fallback)","pair","pair"),
        ("(function() local amount=i.a; return tq.tuple(amount,i.fallback) end)()","tuple","call"),
        ("(function() local tuple=tq.tuple; return tuple(i.a,i.fallback) end)()","tuple","call"),
    ] {
        let provider="local tq=require('typeql')\nlocal p=tq.project()\nlocal Item=p:dimension('Item',tq.Number)\np:metric(Item,'a',tq.Number|tq.Null)\np:metric(Item,'fallback',tq.Integer)\nreturn {project=p,Item=Item}\n";
        let consumer=format!("local tq=require('typeql')\nlocal provider=require('demo.provider')\nlocal out=assert(io.open('consumer-executions','ab'));out:write('x');out:close()\nprovider.project:metric(provider.Item,'total',function(i) return {expression} end)\nreturn true\n");
        let entry="local provider=require('demo.provider')\nrequire('demo.consumer')\nreturn function() return provider end\n";
        let mut lsp=project("demo.model",&[("demo/model.lua",entry),("demo/provider.lua",provider),("demo/consumer.lua",&consumer)]);
        assert_clean_rebuild(&lsp);let executions=fs::read(lsp.root.join("consumer-executions")).unwrap();
        let old=module_cell(&lsp.report(),"demo.consumer","total");let original=lsp.inspect(270,json!({"cell":old}));
        let body=lsp.inspect(271,json!({"cell":original["formula"]["inputs"][1]["Cell"]}));
        assert_eq!(body["formula"]["operation"],operation);assert_eq!(body["result"]["value"]["Metric"]["expression"]["Node"]["tag"],tag);
        let domain=body["result"]["type"]["Metric"]["domain"].clone();
        lsp.saved("demo/provider.lua",&provider.replace("'a',tq.Number|tq.Null","'a',tq.Integer|tq.Null"));assert_clean_rebuild(&lsp);
        let after=lsp.report();assert_eq!(after["attempt"]["modules"],json!(["demo.provider"]));assert_eq!(fs::read(lsp.root.join("consumer-executions")).unwrap(),executions);
        let new=module_cell(&after,"demo.consumer","total");assert_ne!(old,new);
        let changed=lsp.inspect(272,json!({"cell":new}));assert_ne!(changed["result"]["type_hash"],original["result"]["type_hash"]);
        let next=lsp.inspect(273,json!({"cell":changed["formula"]["inputs"][1]["Cell"]}));assert_eq!(next["result"]["type"]["Metric"]["domain"],domain);
        assert_eq!(next["formula"]["operation"],operation);assert_eq!(next["result"]["value"]["Metric"]["expression"]["Node"]["tag"],tag);
        assert_ne!(changed["formula"]["inputs"][1],original["formula"]["inputs"][1]);
    }
}

#[test]
fn c4_saved_products_preserve_original_errors_and_repair_independently_without_lua() {
    let provider="local tq=require('typeql')\nlocal p=tq.project()\nlocal Item=p:dimension('Item',tq.Number)\np:metric(Item,'a',tq.Number)\np:metric(Item,'b',tq.Number)\nreturn {project=p,Item=Item}\n";
    let consumer="local tq=require('typeql')\nlocal provider=require('demo.provider')\nlocal p,Item=provider.project,provider.Item\nlocal out=assert(io.open('consumer-executions','ab'));out:write('x');out:close()\np:metric(Item,'total',function(i) return tq.tuple(i.a+1,0) end)\np:metric(Item,'independent',function(i) return tq.tuple(-i.b,0) end)\np:metric(Item,'uses',function(i) return tq.tuple(i.total,1) end)\nreturn true\n";
    let entry="local provider=require('demo.provider')\nrequire('demo.consumer')\nreturn function() return provider end\n";
    let mut lsp=project("demo.model",&[("demo/model.lua",entry),("demo/provider.lua",provider),("demo/consumer.lua",consumer)]);
    assert_clean_rebuild(&lsp);let executions=fs::read(lsp.root.join("consumer-executions")).unwrap();
    let broken=provider.replace("'a',tq.Number","'a',tq.String").replace("'b',tq.Number","'b',tq.String");
    lsp.saved("demo/provider.lua",&broken);let failed=lsp.rebuild();assert!(!failed["errors"].as_array().unwrap().is_empty());
    let report=lsp.report();assert_eq!(report["attempt"]["modules"],json!(["demo.provider"]));
    let total=lsp.inspect(280,json!({"cell":module_cell(&report,"demo.consumer","total")}));let cause=total["result"]["value"]["Error"].clone();assert!(cause.as_str().is_some_and(|cause|cause.contains("literal type")),"{total}");
    let body=lsp.inspect(281,json!({"cell":total["formula"]["inputs"][1]["Cell"]}));assert_eq!(body["formula"]["operation"],"tuple");assert_eq!(body["result"]["value"]["Error"],cause);
    let primary=lsp.inspect(287,json!({"cell":body["formula"]["inputs"][0]["Cell"]}));assert_eq!(primary["formula"]["operation"],"binary");assert_eq!(primary["result"]["value"]["Error"],cause,"product must retain the original operand error");
    let uses=lsp.inspect(282,json!({"cell":module_cell(&report,"demo.consumer","uses")}));assert_eq!(uses["result"]["value"]["Error"],cause);
    assert_cli_model_error(&lsp,cause.as_str().unwrap());
    let independent=lsp.inspect(283,json!({"cell":module_cell(&report,"demo.consumer","independent")}));let remaining=independent["result"]["value"]["Error"].clone();assert_ne!(remaining,cause,"independent errors must keep distinct causes");
    lsp.saved("demo/provider.lua",&broken.replace("'a',tq.String","'a',tq.Integer"));let partial=lsp.rebuild();assert!(!partial["errors"].as_array().unwrap().is_empty());
    let report=lsp.report();assert_eq!(report["attempt"]["modules"],json!(["demo.provider"]));
    for name in ["total","uses"] {let result=lsp.inspect(284,json!({"cell":module_cell(&report,"demo.consumer",name)}));assert!(result["result"]["value"]["Metric"].is_object(),"{result}");}
    let independent=lsp.inspect(285,json!({"cell":module_cell(&report,"demo.consumer","independent")}));assert_eq!(independent["result"]["value"]["Error"],remaining);
    lsp.saved("demo/provider.lua",&provider.replace("'a',tq.Number","'a',tq.Integer").replace("'b',tq.Number","'b',tq.Integer"));assert_clean_rebuild(&lsp);
    assert_eq!(fs::read(lsp.root.join("consumer-executions")).unwrap(),executions);
    assert!(lsp.inspect(286,json!({"namespace":"@error/demo.consumer"})).as_object().unwrap().is_empty());
}
