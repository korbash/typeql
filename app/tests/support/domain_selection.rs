// D.5–7: public declarations exercise the one shared Rust selection path.
const DOMAINS:&str="local tq=require('typeql');local ns=tq.namespace('core');ns.A=tq.dimension(tq.Number);ns.B=tq.dimension(tq.Number);ns.C=tq.dimension(tq.Number);local A,B,C=ns.A,ns.B,ns.C;ns.Bot=tq.dimension(tq.Number,{parent=A});local Bot=ns.Bot;tq.set_default_namespace(ns);tq.use(ns);";
fn metric_cells(report:&Value,namespace:&str,name:&str)->Vec<String> {
 report["names"].as_array().unwrap().iter().filter(|row|row[0]==namespace && row[1].as_str().is_some_and(|key|key.starts_with(&format!("{name}\0")))).map(|row|row[2]["cell"].as_str().unwrap().to_owned()).collect()
}
fn read_metric(model:&Model,report:&Value,namespace:&str,name:&str)->Value {
 model.rpc("typeql/inspect",json!({"cell":metric(report,namespace,name)}))
}
fn selected_read(model:&Model,report:&Value,name:&str)->Value {
 let publication=read_metric(model,report,"out",name);
 model.rpc("typeql/inspect",json!({"cell":publication["formula"]["inputs"][1]["Cell"]}))
}
#[test]
fn d5_registration_allows_disjoint_and_nested_domains_without_readers() {
 let source=format!("{DOMAINS}A:declare('value',tq.Number);B:declare('value',tq.String);Bot:declare('value',tq.Bool);return true");
 let report=Model::new(&[("demo/model.lua",&source)]).rebuild();assert_eq!(report["errors"],json!([]),"{report}");assert_eq!(metric_cells(&report,"core","value").len(),3);
}
#[test]
fn d5_equal_domains_written_differently_repeat_the_exact_key() {
 for domains in [("A|B","B|A|A"),("A|B","A|(B|A)")] {
 let source=format!("{DOMAINS}local X={};local Y={};X:declare('value',tq.Number);Y:declare('value',tq.String);return true",domains.0,domains.1);
 let report=Model::new(&[("demo/model.lua",&source)]).rebuild();assert!(report["errors"].to_string().contains("duplicate"),"{report}");assert_eq!(metric_cells(&report,"core","value").len(),1,"equal semantic domains are one key");
 assert!(report["errors"].as_array().unwrap().iter().any(|error|error["related"].as_array().is_some_and(|places|places.len()>=2)),"{}",report["errors"]);
 }
}
#[test]
fn d5_crossing_and_unknown_domains_fail_registration_even_when_hidden() {
 for declarations in ["local X=A|B;local Y=B|C;X:declare('value',tq.Number);Y:declare('value',tq.String)","ns.X=tq.dimension(tq.Number,{parent=A});ns.Y=tq.dimension(tq.Number,{parent=A});ns.X:declare('value',tq.Number);ns.Y:declare('value',tq.String)"] {
 let source=format!("{DOMAINS}{declarations};tq.use(ns,{{hide={{'value'}}}});return true");
 let report=Model::new(&[("demo/model.lua",&source)]).rebuild();assert!(report["errors"].to_string().contains("incompatible metric domains core.value"),"{report}");
 assert!(report["errors"].as_array().unwrap().iter().any(|error|error["related"].as_array().is_some_and(|places|places.len()>=2)),"{report}");
 }
}
#[test]
fn d5_full_coverage_then_specificity_and_partial_nullable_application() {
 let source=format!("{DOMAINS}A.value=10;Bot.value='bot';B.value=false;local out=tq.namespace('out');A.with_namespace(out).wide=A.value;Bot.with_namespace(out).narrow=Bot.value;local Union=A|B;Union.with_namespace(out).union=Union.value;return true");
 let model=Model::new(&[("demo/model.lua",&source)]);let report=model.rebuild();assert!(report["errors"].to_string().contains("ambiguous metric value"),"{report}");
 let wide=selected_read(&model,&report,"wide");let narrow=selected_read(&model,&report,"narrow");assert_ne!(wide["formula"]["inputs"][1],narrow["formula"]["inputs"][1]);
 let broad=model.rpc("typeql/inspect",json!({"cell":wide["formula"]["inputs"][1]["Cell"]}));assert_eq!(broad["result"]["type"]["Metric"]["domain"],json!({"Base":{"Declared":{"namespace":"core","name":"A"}}}));
 assert!(read_metric(&model,&report,"out","narrow")["result"]["value"].get("Error").is_none());
 let partial=format!("{DOMAINS}Bot.value='bot';local out=tq.namespace('out');A.with_namespace(out).partial=A.value;return true");let model=Model::new(&[("demo/model.lua",&partial)]);let report=model.rebuild();assert_eq!(report["errors"],json!([]),"{report}");
 assert_eq!(read_metric(&model,&report,"out","partial")["result"]["value"]["Metric"]["properties"]["nullable"],true);
}
#[test]
fn d5_null_does_not_fall_back_and_namespaces_have_no_priority() {
 let source=format!("{DOMAINS}A.value=7;Bot.value=nil;local out=tq.namespace('out');Bot.with_namespace(out).chosen=Bot.value;return true");let model=Model::new(&[("demo/model.lua",&source)]);let report=model.rebuild();assert_eq!(report["errors"],json!([]),"{report}");
 let chosen=selected_read(&model,&report,"chosen");let selected=model.rpc("typeql/inspect",json!({"cell":chosen["formula"]["inputs"][1]["Cell"]}));assert_eq!(selected["result"]["value"]["Metric"]["properties"]["nullable"],true,"{selected}");
 for imports in ["tq.use('left');tq.use('right')","tq.use('right');tq.use('left')"] {
 let source=format!("{DOMAINS}local left=tq.namespace('left');local right=tq.namespace('right');A.with_namespace(left).value=1;A.with_namespace(right).value=2;{imports};local value='Lua local cannot rank metrics';local out=tq.namespace('out');A.with_namespace(out).answer=A.value;return true");
 let report=Model::new(&[("demo/model.lua",&source)]).rebuild();assert!(report["errors"].to_string().contains("ambiguous metric value"),"{report}");
 let places=report["errors"].as_array().unwrap().iter().flat_map(|error|error["related"].as_array().into_iter().flatten()).collect::<Vec<_>>();
 for name in ["left.value","right.value","tq.use(left)","tq.use(right)"] {assert!(places.iter().any(|place|place["name"]==name),"missing declaration/import site {name}: {}",report["errors"]);}
 }
}
#[test]
fn d5_import_diagnostic_sites_move_and_reopen_without_changing_scope_identity() {
 let source=format!("{DOMAINS}\nlocal left=tq.namespace('left')\nlocal right=tq.namespace('right')\nA.with_namespace(left).value=1\nA.with_namespace(right).value=2\ntq.use(left)\ntq.use(right)\nlocal out=tq.namespace('out')\nA.with_namespace(out).answer=A.value\nreturn true\n");
 let model=Model::new(&[("demo/model.lua",&source)]);
 let check=|report:&Value,shift:u64| {
  assert!(report["errors"].to_string().contains("ambiguous metric value"),"{report}");
  let places=report["errors"].as_array().unwrap().iter().flat_map(|error|error["related"].as_array().into_iter().flatten()).collect::<Vec<_>>();
  for (name,marker) in [("left.value","A.with_namespace(left).value"),("right.value","A.with_namespace(right).value"),("tq.use(left)","tq.use(left)"),("tq.use(right)","tq.use(right)")] {
   let line=source.lines().position(|line|line.starts_with(marker)).unwrap() as u64+1+shift;
   assert!(places.iter().any(|place|place["name"]==name && place["line"]==line),"missing current site {name}:{line}: {}",report["errors"]);
  }
 };
 let scope=|report:&Value|report["names"].as_array().unwrap().iter().find(|row|row[0]=="@project/file-scopes").unwrap()[2]["cell"].clone();
 let first=model.rebuild();check(&first,0);
 let moved=model.save("demo/model.lua",&format!("\n\n{source}"));check(&moved,2);
 assert_eq!(scope(&first),scope(&moved));assert_eq!(moved["attempt"]["new_cells"],0);
 assert!(model.command(&["owner","stop"]).status.success());
 let reopened=model.rebuild();check(&reopened,2);assert_eq!(scope(&first),scope(&reopened));
}
#[test]
fn d6_new_domain_candidate_reselects_and_disappearance_repairs_without_consumer_lua() {
 let base=format!("{DOMAINS}local extra=tq.namespace('extra');A.with_namespace(extra).value=1;return true");
 let empty="local tq=require('typeql');return true";
 let narrow="local tq=require('typeql');local core=tq.namespace('core');local extra=tq.namespace('extra');core.Bot.with_namespace(extra).value='bot';return true";
 let consumer="local tq=require('typeql');local core=tq.namespace('core');tq.use('extra');local f=assert(io.open('executions','ab'));f:write('x');f:close();local out=tq.namespace('out');core.Bot.with_namespace(out).chosen=core.Bot.value;return true";
 let model=Model::new(&[("demo/model.lua","require('demo.base');require('demo.extra');require('demo.consumer');return true"),("demo/base.lua",&base),("demo/extra.lua",empty),("demo/consumer.lua",consumer)]);
 let first=model.rebuild();assert_eq!(first["errors"],json!([]),"{first}");let before=selected_read(&model,&first,"chosen");
 assert!(before["formula"]["inputs"].as_array().unwrap().iter().any(|input|input["Name"]==json!({"namespace":"extra","name":"value","domain":"*"})),"missing exact name-family subscription: {before}");
 let added=model.save("demo/extra.lua",narrow);assert_eq!(added["errors"],json!([]),"{added}");assert_eq!(metric_cells(&added,"extra","value").len(),2);
 let selected=selected_read(&model,&added,"chosen");assert_ne!(before["formula"]["inputs"][1],selected["formula"]["inputs"][1]);
 let removed=model.save("demo/extra.lua",empty);assert_eq!(removed["errors"],json!([]),"{removed}");assert_eq!(metric(&first,"out","chosen"),metric(&removed,"out","chosen"));
 let repaired=model.save("demo/extra.lua",narrow);assert_eq!(repaired["errors"],json!([]),"{repaired}");assert_eq!(metric(&added,"out","chosen"),metric(&repaired,"out","chosen"));
 assert_eq!(fs::read(model.0.join("executions")).unwrap(),b"x");
 for report in [&added,&removed,&repaired] {assert!(!report["attempt"]["modules"].as_array().unwrap().iter().any(|module|module=="demo.consumer"),"{report}");}
}
#[test]
fn d7_hover_completion_definition_and_execution_share_domain_selection() {
 let source="local tq=require('typeql')\nlocal ns=tq.namespace('core')\nns.A=tq.dimension(tq.Number)\nns.Bot=tq.dimension(tq.Number,{parent=ns.A})\ntq.set_default_namespace(ns)\ntq.use(ns)\nns.A.value=10\nns.Bot.value='bot'\nlocal out=tq.namespace('out')\nns.Bot.with_namespace(out).chosen=ns.Bot.value\nreturn true\n";
 let model=Model::new(&[("demo/model.lua",source)]);let report=model.rebuild();assert_eq!(report["errors"],json!([]),"{report}");
 let params=json!({"textDocument":{"uri":typeql_lsp::platform::file_uri(&model.0.join("demo/model.lua"))},"position":{"line":9,"character":41}});
 let definition=model.rpc("textDocument/definition",params.clone());assert_eq!(definition["range"]["start"]["line"],7,"{definition}");
 let hover=model.rpc("textDocument/hover",params.clone());assert!(hover["contents"]["value"].as_str().is_some_and(|text|text.contains("String") && text.contains("#L8")),"{hover}");
 let completion=model.rpc("textDocument/completion",params);assert!(completion["items"].as_array().is_some_and(|items|items.iter().any(|item|item["label"]=="value")),"{completion}");
 let selected=selected_read(&model,&report,"chosen");let selected_cell=selected["formula"]["inputs"][1]["Cell"].as_str().unwrap();let declaration=model.rpc("typeql/inspect",json!({"cell":selected_cell}));assert_eq!(declaration["result"]["type"],read_metric(&model,&report,"out","chosen")["result"]["type"]);
}

#[test]
fn d6_domain_changes_repeat_registration_and_reselect_without_consumer_lua() {
 let base=format!("{DOMAINS}local extra=tq.namespace('extra');local X=A|B;X.with_namespace(extra).value=1;return true");
 let provider="local tq=require('typeql');local core=tq.namespace('core');local X=core.C;X.with_namespace(tq.namespace('extra')).value=2;return true";
 let consumer="local tq=require('typeql');local core=tq.namespace('core');tq.use('extra');local f=assert(io.open('executions','ab'));f:write('x');f:close();local out=tq.namespace('out');core.C.with_namespace(out).chosen=core.C.value;return true";
 let model=Model::new(&[("demo/model.lua","require('demo.base');require('demo.extra');require('demo.consumer');return true"),("demo/base.lua",&base),("demo/extra.lua",provider),("demo/consumer.lua",consumer)]);
 let first=model.rebuild();assert_eq!(first["errors"],json!([]),"{first}");
 let changed=model.save("demo/extra.lua",&provider.replace("local X=core.C","local X=core.B|core.C"));assert!(changed["errors"].to_string().contains("incompatible metric domains extra.value"),"{changed}");
 let repaired=model.save("demo/extra.lua",provider);assert_eq!(repaired["errors"],json!([]),"{repaired}");assert_eq!(metric(&first,"out","chosen"),metric(&repaired,"out","chosen"));assert_eq!(fs::read(model.0.join("executions")).unwrap(),b"x");
}

#[test]
fn d5_aliases_and_repeated_views_of_one_object_do_not_compete() {
 let source=format!("{DOMAINS}A:declare('value',tq.Number);local alias=tq.namespace('alias');A.with_namespace(alias).value=A.value;tq.use(alias);local include=tq.namespace('include');include:include(ns:only{{'value'}});tq.use(include);local out=tq.namespace('out');A.with_namespace(out).chosen=A.value;return true");
 let model=Model::new(&[("demo/model.lua",&source)]);let report=model.rebuild();assert_eq!(report["errors"],json!([]),"{}",report["errors"]);assert!(read_metric(&model,&report,"out","chosen")["result"]["value"].get("Error").is_none());
}
#[test]
fn d7_selected_name_cycles_keep_the_original_cause_and_repair_without_consumer_lua() {
 let provider=format!("{DOMAINS}A.x=A.y+1;A.y=A.x+1;return true");
 let consumer="local tq=require('typeql');local ns=tq.use('core');local f=assert(io.open('executions','ab'));f:write('x');f:close();ns.A.with_namespace(tq.namespace('out')).dependent=ns.A.x+3;return true";
 let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.consumer');return true"),("demo/provider.lua",&provider),("demo/consumer.lua",consumer)]);
 let bad=model.rebuild();assert!(bad["errors"].to_string().contains("cyclic metric names"),"{}",bad["errors"]);let x=read_metric(&model,&bad,"core","x");let dependent=read_metric(&model,&bad,"out","dependent");assert_eq!(x["result"]["value"]["Error"],dependent["result"]["value"]["Error"]);
 let fixed=model.save("demo/provider.lua",&provider.replace("A.x=A.y+1","A.x=1"));assert_eq!(fixed["errors"],json!([]),"{}",fixed["errors"]);assert_eq!(fs::read(model.0.join("executions")).unwrap(),b"x");
}
#[test]
fn d6_symbolic_domain_changes_have_the_same_exact_identity_as_a_fresh_build() {
 let provider=format!("{DOMAINS}ns.Subject=tq.dimension(tq.Number,{{parent=A}});return true");
 let consumer="local tq=require('typeql');local core=tq.namespace('core');local f=assert(io.open('executions','ab'));f:write('x');f:close();core.Subject.with_namespace(tq.namespace('out')):declare('value',tq.Number);return true";
 let reader="local tq=require('typeql');local core=tq.namespace('core');tq.use('out');local f=assert(io.open('reads','ab'));f:write('x');f:close();core.Subject.with_namespace(tq.namespace('results')).dependent=core.Subject.value+1;return true";
 let entry="require('demo.provider');require('demo.consumer');require('demo.reader');return true";
 let model=Model::new(&[("demo/model.lua",entry),("demo/provider.lua",&provider),("demo/consumer.lua",consumer),("demo/reader.lua",reader)]);
 let first=model.rebuild();assert_eq!(first["errors"],json!([]),"{}",first["errors"]);
 let new_source=provider.replace("{parent=A}","{parent=B}");let changed=model.save("demo/provider.lua",&new_source);assert_eq!(changed["errors"],json!([]),"{}",changed["errors"]);
 let fresh=Model::new(&[("demo/model.lua",entry),("demo/provider.lua",&new_source),("demo/consumer.lua",consumer),("demo/reader.lua",reader)]).rebuild();assert_eq!(fresh["errors"],json!([]),"{}",fresh["errors"]);
 assert_eq!(metric(&changed,"out","value"),metric(&fresh,"out","value"));assert_eq!(metric(&changed,"results","dependent"),metric(&fresh,"results","dependent"));
 let key=|report:&Value|report["names"].as_array().unwrap().iter().find(|row|row[0]=="out"&&row[1].as_str().is_some_and(|name|name.starts_with("value\0"))).unwrap()[1].clone();assert_eq!(key(&changed),key(&fresh));assert_ne!(key(&first),key(&changed));assert_eq!(metric_cells(&changed,"out","value").len(),1,"the old exact key is retired");
 let info=read_metric(&model,&changed,"out","value");assert_eq!(info["refcount"].as_u64(),info["users"].as_array().map(|users|users.len() as u64));
 assert_eq!(fs::read(model.0.join("executions")).unwrap(),b"x");
 let replay=model.save("demo/consumer.lua",&consumer.replace("f:write('x')","f:write('y')"));assert_eq!(replay["errors"],json!([]),"{}",replay["errors"]);assert_eq!(metric(&replay,"out","value"),metric(&fresh,"out","value"));assert_eq!(metric_cells(&replay,"out","value").len(),1);assert_eq!(fs::read(model.0.join("executions")).unwrap(),b"xy");
 let restored=model.save("demo/provider.lua",&provider);assert_eq!(restored["errors"],json!([]),"{}",restored["errors"]);assert_eq!(metric(&restored,"out","value"),metric(&first,"out","value"));assert_eq!(key(&restored),key(&first));assert_eq!(metric_cells(&restored,"out","value").len(),1);assert_eq!(fs::read(model.0.join("executions")).unwrap(),b"xy");
 let collision_source=provider.replace("ns.Subject=tq.dimension(tq.Number,{parent=A})","ns.Subject=B;B.with_namespace(tq.namespace('out')).value=2");
 let collision=model.save("demo/provider.lua",&collision_source);assert!(collision["errors"].to_string().contains("duplicate metric domain out.value"),"{}",collision["errors"]);
 let fixed=model.save("demo/provider.lua",&provider);assert_eq!(fixed["errors"],json!([]),"{}",fixed["errors"]);assert_eq!(metric(&fixed,"out","value"),metric(&first,"out","value"));assert_eq!(metric(&fixed,"results","dependent"),metric(&first,"results","dependent"));assert_eq!(metric_cells(&fixed,"out","value").len(),1);assert_eq!(fs::read(model.0.join("reads")).unwrap(),b"x");assert_eq!(fs::read(model.0.join("executions")).unwrap(),b"xy");
}
