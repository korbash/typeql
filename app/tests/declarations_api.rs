//! Active file-scope/namespace acceptance against the matching executable.
use serde_json::{json,Value};
use std::{fs,path::PathBuf,process::{Command,Output}};
struct Model(PathBuf);
impl Model {
    fn new(files:&[(&str,&str)])->Self {
        let root=std::env::temp_dir().join(format!("typeql-file-scope-{}",uuid::Uuid::new_v4()));fs::create_dir_all(&root).unwrap();
        let sdk=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        fs::write(root.join("typeql.json"),json!({"library":sdk,"entrypoint":"demo.model"}).to_string()).unwrap();
        for (path,source) in files {let path=root.join(path);fs::create_dir_all(path.parent().unwrap()).unwrap();fs::write(path,source).unwrap();}
        Self(root)
    }
    fn command(&self,args:&[&str])->Output {
        Command::new(env!("CARGO_BIN_EXE_typeql-lsp")).args(args).current_dir(&self.0)
            .env("TYPEQL_SELECTED_LAUNCHER","test").env("TYPEQL_EXPLORER_AUTOSTART","0").env("TYPEQL_EDITOR_BRIDGE","0")
            .env_remove("TYPEQL_ROOT").env_remove("TYPEQL_STORE_FILE").output().unwrap()
    }
    fn rebuild(&self)->Value {
        let output=self.command(&["rebuild"]);assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));serde_json::from_slice(&output.stdout).unwrap()
    }
    fn rpc(&self,method:&str,params:Value)->Value {
        use std::io::BufReader;use std::process::Stdio;use typeql_lsp::protocol::{read_message,write_message};
        let mut child=Command::new(env!("CARGO_BIN_EXE_typeql-lsp")).arg("--stdio").current_dir(&self.0)
            .env("TYPEQL_SELECTED_LAUNCHER","test").env("TYPEQL_EXPLORER_AUTOSTART","0").env("TYPEQL_EDITOR_BRIDGE","0")
            .env_remove("TYPEQL_ROOT").env_remove("TYPEQL_STORE_FILE").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().unwrap();
        let mut input=child.stdin.take().unwrap();let mut output=BufReader::new(child.stdout.take().unwrap());
        write_message(&mut input,&json!({"id":1,"method":"initialize","params":{}})).unwrap();
        loop {let reply=read_message(&mut output).unwrap().expect("initialize reply");if reply["id"]==1 {break;}}
        write_message(&mut input,&json!({"method":"initialized","params":{}})).unwrap();
        write_message(&mut input,&json!({"id":2,"method":method,"params":params})).unwrap();
        let reply=loop {let reply=read_message(&mut output).unwrap().expect("request reply");if reply["id"]==2 {break reply;}if reply["method"]=="window/workDoneProgress/create" {write_message(&mut input,&json!({"id":reply["id"],"result":null})).unwrap();}};
        let _=child.kill();let _=child.wait();assert!(reply.get("error").is_none(),"{reply}");reply["result"].clone()
    }
    fn save(&self,path:&str,source:&str)->Value {
        fs::write(self.0.join(path),source).unwrap();
        self.rpc("typeql/rebuild",json!({}))
    }
    fn raw(&self,source:&str)->Output {fs::write(self.0.join("script.lua"),source).unwrap();self.command(&["--run","script.lua"])}
}
impl Drop for Model {fn drop(&mut self) {let _=self.command(&["owner","stop"]);if !std::thread::panicking(){let _=fs::remove_dir_all(&self.0);}else{eprintln!("retained {}",self.0.display());}}}

fn metric(report:&Value,namespace:&str,name:&str)->String {
 report["names"].as_array().unwrap().iter().find(|row|row[0]==namespace && row[1].as_str().is_some_and(|key|key.split('\0').next()==Some(name)) && row[1].as_str().unwrap().contains('\0')).unwrap_or_else(||panic!("missing {namespace}.{name}: {report}"))[2]["cell"].as_str().unwrap().into()
}
const SETUP:&str="local tq=require('typeql');local ns=tq.namespace('core');ns.Item=tq.dimension(tq.Number);local Item=ns.Item;tq.set_default_namespace(ns);tq.use(ns);";
#[test]
fn d1_named_bases_are_independent_and_computed_formulas_share() {
 let source=format!("{SETUP}Item:declare('a',tq.Number);Item:declare('b',tq.Number);Item.one=Item.a+1;Item.two=Item.a+1;return true");
 let model=Model::new(&[("demo/model.lua",&source)]);let report=model.rebuild();assert_eq!(report["errors"],json!([]));assert_ne!(metric(&report,"core","a"),metric(&report,"core","b"));assert_eq!(metric(&report,"core","one"),metric(&report,"core","two"));
 let output=model.raw("local tq=require('typeql');assert(tq.metric==nil and tq.import==nil and tq.result==nil)");assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
}
#[test]
fn d2_file_namespaces_defaults_and_definition_file() {
 let helper="local tq=require('typeql');local ns=tq.namespace('helper');tq.set_default_namespace(ns);return function(Item) Item:declare('from_helper',tq.Number) end";
 let source=format!("{SETUP}local first=tq.file_namespace('output');assert(first==tq.file_namespace('output'));assert(first~=tq.file_namespace('storage'));require('demo.helper')(Item);Item:declare('own',tq.Number);return true");
 let report=Model::new(&[("demo/model.lua",&source),("demo/helper.lua",helper)]).rebuild();assert_eq!(report["errors"],json!([]));metric(&report,"helper","from_helper");metric(&report,"core","own");
 let bad=format!("{SETUP}tq.set_default_namespace(ns);return true");let report=Model::new(&[("demo/model.lua",&bad)]).rebuild();assert!(report["errors"].to_string().contains("duplicate"),"{report}");
}
#[test]
fn d3_use_options_only_transform_metrics_and_include_is_explicit() {
 let provider="local tq=require('typeql');local ns=tq.namespace('core');ns.user=tq.dimension(tq.Number);ns.purchase=tq.dimension(tq.Number);ns.purchase.with_namespace(ns):declare('user',ns.user);return true";
 for (options,visible) in [("only={'user'}","user"),("hide={'unused'}","user"),("rename={user='buyer'}","buyer"),("prefix='pre_'","pre_user"),("suffix='_suf'","user_suf")] {
 let source=format!("local tq=require('typeql');require('demo.provider');local ns=tq.use('core',{{{options}}});assert(ns.user and ns.purchase);local selected=ns.purchase.{visible};local view=ns:only{{'user'}}:rename{{user='buyer'}};local out=tq.namespace('out');out:include(view);tq.use(out);ns.purchase.with_namespace(out).copy=ns.purchase.buyer;ns.purchase.with_namespace(out).selected=selected;return true");
 let report=Model::new(&[("demo/model.lua",&source),("demo/provider.lua",provider)]).rebuild();assert_eq!(report["errors"],json!([]));metric(&report,"out","copy");
 }
 let hidden="local tq=require('typeql');require('demo.provider');local ns=tq.use('core',{hide={'user'}});assert(ns.user and ns.purchase);local out=tq.namespace('out');ns.purchase.with_namespace(out).hidden=ns.purchase.user;return true";
 let report=Model::new(&[("demo/model.lua",hidden),("demo/provider.lua",provider)]).rebuild();assert!(report["errors"].to_string().contains("no metric user"));
 let bridge="local tq=require('typeql');tq.use('core');tq.namespace('bridge');return true";
 let source=hidden.replace("tq.use('core',{hide={'user'}})","tq.namespace('core');require('demo.bridge');tq.use('bridge')");
 let report=Model::new(&[("demo/model.lua",&source),("demo/provider.lua",provider),("demo/bridge.lua",bridge)]).rebuild();assert!(report["errors"].to_string().contains("no metric user"));
}
#[test]
fn d4_qualified_receivers_and_file_top_level_contract() {
 let source="local tq=require('typeql');local ns=tq.namespace('core');ns.Item=tq.dimension(tq.Number);local qualified=ns.Item.with_namespace(ns);assert(tq.is_dimension(qualified));ns.Alias=qualified;qualified:declare('a',tq.Number);qualified.total=qualified.a+1;return true";
 let report=Model::new(&[("demo/model.lua",source)]).rebuild();assert_eq!(report["errors"],json!([]),"{report}");metric(&report,"core","total");let rows=report["names"].as_array().unwrap();assert_eq!(rows.iter().find(|r|r[0]=="core"&&r[1]=="Item").unwrap()[2]["cell"],rows.iter().find(|r|r[0]=="core"&&r[1]=="Alias").unwrap()[2]["cell"]);
 let bad="local tq=require('typeql');local function f() tq.set_default_namespace(tq.namespace('core')) end;f();return true";let report=Model::new(&[("demo/model.lua",bad)]).rebuild();assert!(report["errors"].to_string().contains("file top level"),"{report}");
}
#[test]
fn d8_exact_publication_duplicates_and_owner_replacement() {
 let source=format!("{SETUP}Item:declare('a',tq.Number);Item.total=Item.a+1;return true");let model=Model::new(&[("demo/model.lua",&source)]);let first=model.rebuild();assert_eq!(first["errors"],json!([]));let old=metric(&first,"core","total");let next=model.save("demo/model.lua",&source.replace("Item.a+1","Item.a+2"));assert_eq!(next["errors"],json!([]));assert_ne!(old,metric(&next,"core","total"));
 for suffix in ["Item:declare('a',tq.Number)","ns.Item=ns.Item"] {let report=model.save("demo/model.lua",&source.replace("return true",&format!("{suffix};return true")));assert!(report["errors"].to_string().contains("duplicate"),"{report}");}
}
#[test]
fn d10_removed_map_and_anonymous_declaration_paths_are_rejected() {
 for source in ["local tq=require('typeql');tq.use('core',{map=function(n)return n end})", "local tq=require('typeql');tq.metric(tq.Number,tq.Number)","local tq=require('typeql');tq.import('core','Item')","local tq=require('typeql');tq.result('x',{})"] {
 let report=Model::new(&[("demo/model.lua",source)]).rebuild();assert!(!report["errors"].as_array().unwrap().is_empty(),"{source}: {report}");
 }
}

#[test]
fn d8_memo_cannot_republish_the_same_exact_key() {
 let helper="local tq=require('typeql');local ns=tq.namespace('shared');tq.set_default_namespace(ns);return function(Item) return Item:declare('a',tq.Number) end";
 let source=format!("{SETUP}local f=require('demo.factory');f(Item);f(Item);return true");
 let report=Model::new(&[("demo/model.lua",&source),("demo/factory.lua",helper)]).rebuild();assert!(report["errors"].to_string().contains("duplicate"),"{}",report["errors"]);
}
#[test]
fn d8_alias_dependency_retargets_without_consumer_lua() {
 let provider="local tq=require('typeql');local ns=tq.namespace('core');ns.Item=tq.dimension(tq.Number);local Item=ns.Item;tq.set_default_namespace(ns);tq.use(ns);Item:declare('a',tq.Number);Item.base=Item.a+1;return true";
 let consumer="local tq=require('typeql');local ns=tq.use('core');local file=assert(io.open('executions','ab'));file:write('x');file:close();local out=tq.namespace('out');ns.Item.with_namespace(out).alias=ns.Item.base;return true";
 let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.consumer');return true"),("demo/provider.lua",provider),("demo/consumer.lua",consumer)]);
 let first=model.rebuild();assert_eq!(first["errors"],json!([]));let old=metric(&first,"out","alias");let next=model.save("demo/provider.lua",&provider.replace("Item.a+1","Item.a+2"));assert_eq!(next["errors"],json!([]));assert_ne!(old,metric(&next,"out","alias"));assert_eq!(fs::read(model.0.join("executions")).unwrap(),b"x");
}

#[test]
fn d2_default_and_file_namespace_do_not_import_and_use_covers_the_file() {
 let no_import=SETUP.replace("tq.use(ns);","");
 let report=Model::new(&[("demo/model.lua",&format!("{no_import}Item:declare('a',tq.Number);Item.total=Item.a+1;return true"))]).rebuild();assert!(report["errors"].to_string().contains("no metric a"));
 for (index,source) in [format!("{SETUP}Item:declare('a',tq.Number);Item.total=Item.a+1;return true"),format!("{no_import}Item:declare('a',tq.Number);Item.total=Item.a+1;tq.use(ns);return true")].iter().enumerate(){let report=Model::new(&[("demo/model.lua",source)]).rebuild();assert_eq!(report["errors"],json!([]),"late use {index}");}
 let source=format!("{SETUP}local out=tq.file_namespace('output');Item.with_namespace(out).hidden=1;Item.total=Item.hidden;return true");let report=Model::new(&[("demo/model.lua",&source)]).rebuild();assert!(report["errors"].to_string().contains("no metric hidden"));
}
#[test]
fn d8_narrow_publication_leaves_the_wide_declaration_unchanged() {
 let source=format!("{SETUP}Item:declare('email',tq.String);return true");let model=Model::new(&[("demo/model.lua",&source)]);let first=model.rebuild();assert_eq!(first["errors"],json!([]));let original=metric(&first,"core","email");
 let extended=source.replace("return true","ns.Bot=tq.dimension(tq.Number,{parent=Item});ns.Bot.email='bot';return true");let next=model.save("demo/model.lua",&extended);assert_eq!(next["errors"],json!([]));let emails=next["names"].as_array().unwrap().iter().filter(|row|row[0]=="core"&&row[1].as_str().is_some_and(|name|name.starts_with("email\0"))).collect::<Vec<_>>();assert_eq!(emails.len(),2);assert!(emails.iter().any(|row|row[2]["cell"]==original));
}
#[test]
fn c4_original_error_and_namespace_diagnostics_disappear_after_repair() {
 let provider="local tq=require('typeql');local ns=tq.namespace('core');ns.Item=tq.dimension(tq.Number);local Item=ns.Item;tq.set_default_namespace(ns);tq.use(ns);Item:declare('a',tq.String);Item.base=Item.a+1;return true";
 let consumer="local tq=require('typeql');local ns=tq.use('core');local f=assert(io.open('executions','ab'));f:write('x');f:close();local out=tq.namespace('out');ns.Item.with_namespace(out).alias=ns.Item.base;return true";
 let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.consumer');return true"),("demo/provider.lua",provider),("demo/consumer.lua",consumer)]);let bad=model.rebuild();assert!(!bad["errors"].as_array().unwrap().is_empty());
 let base=model.rpc("typeql/inspect",json!({"cell":metric(&bad,"core","base")}));let alias=model.rpc("typeql/inspect",json!({"cell":metric(&bad,"out","alias")}));assert_eq!(base["result"]["value"]["Error"],alias["result"]["value"]["Error"]);assert!(base["result"]["value"]["Error"].is_string());
 let fixed=model.save("demo/provider.lua",&provider.replace("'a',tq.String","'a',tq.Number"));assert_eq!(fixed["errors"],json!([]));assert!(!fixed["names"].as_array().unwrap().iter().any(|row|matches!(row[0].as_str(),Some("@error/demo.provider"|"@error/demo.consumer"))));assert_eq!(fs::read(model.0.join("executions")).unwrap(),b"x");
}

#[test]
fn builtin_unit_accepts_receiver_publication() {
 let source="local tq=require('typeql');local ns=tq.namespace('totals');tq.Unit.with_namespace(ns).value=1;return true";
 let model=Model::new(&[("demo/model.lua",source)]);let report=model.rebuild();assert_eq!(report["errors"],json!([]),"{report}");
 let value=model.rpc("typeql/inspect",json!({"cell":metric(&report,"totals","value")}));
 assert_eq!(value["result"]["type"]["Metric"]["domain"],json!({"Base":{"Builtin":"Unit"}}),"{value}");
}

include!("support/domain_selection.rs");

fn display(model:&Model,path:&str)->Value {
 model.rpc("typeql/explorer",json!({"args":["--explorer",json!({"method":"display","selector":{"path":model.0.join(path)}}).to_string()]}))
}
fn column_names(display:&Value)->Vec<&str> {display["columns"].as_array().unwrap().iter().map(|column|column["name"].as_str().unwrap()).collect()}

#[test]
fn d9_returned_dimension_uses_request_scope_and_direct_imported_names() {
 let provider="local tq=require('typeql');local ns=tq.namespace('core');ns.Item=tq.dimension(tq.Number);ns.User=tq.dimension(tq.Number);local Item=ns.Item;tq.set_default_namespace(ns);tq.use(ns);Item:declare('id',tq.Number,{inverse=true});Item:declare('amount',tq.Number);Item:declare('optional',tq.String,{nullable=true});Item:declare('buyer',ns.User);ns.User:declare('email',tq.String);Item.total=Item.amount+1;return Item";
 let model=Model::new(&[("demo/model.lua",provider),("demo/view.lua","local tq=require('typeql');local Item=require('demo.model');tq.use('core',{only={'amount','optional','buyer','total'},hide={'amount'},rename={total='sum'},prefix='out_',suffix='_v'});return Item")]);
 let first=model.rebuild();assert_eq!(first["errors"],json!([]),"{first}");
 let original=display(&model,"demo/model.lua");
 assert_eq!(column_names(&original),vec!["amount","buyer","id","optional","total"]);
 // Load the view as part of the saved model, then show its returned set.
 let main=provider.replace("return Item","require('demo.view');return Item");
 // Avoid a runtime require cycle: view addresses the namespace, not provider code.
 fs::write(model.0.join("demo/view.lua"),"local tq=require('typeql');tq.use('core',{only={'optional','buyer','total'},rename={total='sum'},prefix='out_',suffix='_v'});return tq.namespace('core').Item").unwrap();
 let report=model.save("demo/model.lua",&main);assert_eq!(report["errors"],json!([]),"{report}");
 let shown=display(&model,"demo/view.lua");
 assert_eq!(column_names(&shown),vec!["out_buyer_v","out_optional_v","out_sum_v"]);
 assert_eq!(shown["dimension"],original["dimension"],"display scope must not alter the returned set or its identity");
 assert_eq!(shown["columns"][0]["value"]["kind"],"reference");
 assert!(shown["columns"][0]["value"].get("label").is_none());
 assert!(shown["columns"][0].get("columns").is_none());
 assert_eq!(shown["columns"][1]["nullable"],true);
 assert_eq!(shown["columns"][2]["binding"]["exported_name"],"total");
 let before=model.rpc("typeql/rebuild",json!({}));
 for _ in 0..3 {assert_eq!(display(&model,"demo/view.lua"),shown);}
 let after=model.rpc("typeql/rebuild",json!({}));
 assert_eq!(before["names"],after["names"]);
 assert_eq!(after["attempt"]["modules_executed"],0);
 assert_eq!(after["attempt"]["new_cells"],0);
 let out=model.command(&["preview","--explorer",&json!({"method":"display","selector":{"path":model.0.join("demo/view.lua")}}).to_string()]);
 assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stderr));
 assert_eq!(serde_json::from_slice::<Value>(&out.stdout).unwrap(),shown);
}

#[test]
fn d9_qualified_return_and_saved_expression_choose_the_explicit_namespace_view() {
 let source=format!("{SETUP}Item:declare('a',tq.Number);Item.total=Item.with_namespace(ns).a+1;return Item.with_namespace(ns:only{{'total'}}:rename{{total='answer'}}:prefix('v_'))");
 let model=Model::new(&[("demo/model.lua",&source)]);let report=model.rebuild();assert_eq!(report["errors"],json!([]),"{report}");
 let shown=display(&model,"demo/model.lua");assert_eq!(column_names(&shown),vec!["v_answer"]);
 let row=report["names"].as_array().unwrap().iter().find(|row|row[0]=="core"&&row[1]=="Item").unwrap();
 let request=json!({"method":"display","selector":{"saved":{"cell":row[2]["cell"],"namespace":"core","name":"Item"}},"scope":{"path":model.0.join("demo/model.lua"),"namespace":"core","views":[{"only":["a"]}]}});
 let explicit=model.rpc("typeql/explorer",json!({"args":["--explorer",request.to_string()]}));
 assert_eq!(column_names(&explicit),vec!["a"]);assert_eq!(shown["dimension"],explicit["dimension"]);
 let none=model.save("demo/model.lua",&source.replace("tq.use(ns);", "").replace("return Item.with_namespace(ns:only{'total'}:rename{total='answer'}:prefix('v_'))","return Item"));
 assert_eq!(none["errors"],json!([]),"{none}");assert!(column_names(&display(&model,"demo/model.lua")).is_empty());
}

#[test]
fn d9_ambiguity_is_an_error_and_inapplicable_names_are_not_columns() {
 let source=format!("{SETUP}Item:declare('a',tq.Number);local other=tq.namespace('other');Item.with_namespace(other):declare('a',tq.Number);tq.use(other);return Item");
 let model=Model::new(&[("demo/model.lua",&source)]);assert_eq!(model.rebuild()["errors"],json!([]));
 let out=model.command(&["preview","--explorer",&json!({"method":"display","selector":{"path":model.0.join("demo/model.lua")}}).to_string()]);
 assert!(!out.status.success());let error=String::from_utf8_lossy(&out.stderr);assert!(error.contains("ambiguous metric a")&&error.contains("core")&&error.contains("other"),"{error}");
 let report=model.save("demo/model.lua",&source.replace("tq.use(other);", ""));assert_eq!(report["errors"],json!([]));assert_eq!(column_names(&display(&model,"demo/model.lua")),vec!["a"]);
}

#[test]
fn d9_namespace_changes_refresh_columns_without_reexecuting_the_saved_reader() {
 let provider=format!("{SETUP}Item:declare('a',tq.Number);require('demo.view');return Item");
 let view="local tq=require('typeql');tq.use('core',{prefix='v_'});return tq.namespace('core').Item";
 let model=Model::new(&[("demo/model.lua",&provider),("demo/view.lua",view)]);assert_eq!(model.rebuild()["errors"],json!([]));
 let before=display(&model,"demo/view.lua");assert_eq!(column_names(&before),vec!["v_a"]);
 let report=model.save("demo/model.lua",&provider.replace("require('demo.view')","Item:declare('late',tq.String,{nullable=true});require('demo.view')"));assert_eq!(report["errors"],json!([]),"{report}");
 assert_eq!(report["attempt"]["modules_executed"],1,"{report}");
 let after=display(&model,"demo/view.lua");assert_eq!(column_names(&after),vec!["v_a","v_late"]);assert_eq!(before["dimension"],after["dimension"]);
 // Reopening the owner restores the same current module descriptor.
 assert!(model.command(&["owner","stop"]).status.success());assert_eq!(display(&model,"demo/view.lua"),after);
}

#[test]
fn d9_anonymous_return_preserves_the_exact_set_through_reuse_reopen_and_replacement() {
 let source=format!("{SETUP}Item:declare('amount',tq.Number);ns.Other=tq.dimension(tq.Number);ns.Third=tq.dimension(tq.Number);return Item | ns.Other");
 let model=Model::new(&[("demo/model.lua",&source)]);let report=model.rebuild();assert_eq!(report["errors"],json!([]),"{report}");
 let first=display(&model,"demo/model.lua");let cell=first["dimension"]["cell"].clone();assert_eq!(column_names(&first),vec!["amount"]);
 assert!(model.command(&["owner","stop"]).status.success());assert_eq!(display(&model,"demo/model.lua"),first);
 let report=model.save("demo/model.lua",&source.replace("return Item | ns.Other","return Item | ns.Third"));assert_eq!(report["errors"],json!([]),"{report}");
 let second=display(&model,"demo/model.lua");assert_ne!(second["dimension"]["cell"],cell);assert_ne!(second["dimension"]["source"],first["dimension"]["source"]);
 let report=model.save("demo/model.lua","return true");assert_eq!(report["errors"],json!([]));
 let out=model.command(&["preview","--explorer",&json!({"method":"display","selector":{"path":model.0.join("demo/model.lua")}}).to_string()]);assert!(!out.status.success());
 assert!(report["names"].as_array().unwrap().iter().all(|row|row[0]!="@project/module-returns"));
}

#[test]
fn d9_partial_metric_is_nullable_without_narrowing_the_returned_dimension() {
 let source=format!("{SETUP}ns.Bot=tq.dimension(tq.Number,{{parent=Item}});ns.Bot:declare('bot_value',tq.String);Item:declare('id',tq.Number,{{inverse=true}});return Item");
 let model=Model::new(&[("demo/model.lua",&source)]);assert_eq!(model.rebuild()["errors"],json!([]));
 let full=display(&model,"demo/model.lua");assert_eq!(column_names(&full),vec!["bot_value","id"]);assert_eq!(full["columns"][0]["nullable"],true);assert_eq!(full["columns"][0]["applicability"],"partial");
 let report=model.save("demo/model.lua",&source.replace("tq.use(ns);","tq.use(ns,{only={'bot_value'}});"));assert_eq!(report["errors"],json!([]));
 let hidden=display(&model,"demo/model.lua");assert_eq!(column_names(&hidden),vec!["bot_value"]);assert_eq!(hidden["dimension"],full["dimension"],"hiding ID and adding a nullable column never projects or merges the row set");
}

#[test]
fn d9_legacy_query_documents_cannot_unwrap_dimensions_into_another_display_path() {
 let model=Model::new(&[("demo/model.lua","return true")]);
 let out=model.raw("local tq=require('typeql');local ok,error=pcall(require('typeql.query_document').document,tq.Number);assert(not ok and tostring(error):find('saved file or expression scope',1,true));print('ok')");
 assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stderr));
}

#[test]
fn d9_invalid_saved_source_never_displays_its_previous_return() {
 let source=format!("{SETUP}Item:declare('a',tq.Number);return Item");
 let model=Model::new(&[("demo/model.lua",&source)]);assert_eq!(model.rebuild()["errors"],json!([]));let before=display(&model,"demo/model.lua");
 let broken=model.save("demo/model.lua",&source.replace("return Item","local broken = ("));assert!(!broken["errors"].as_array().unwrap().is_empty());
 let out=model.command(&["preview","--explorer",&json!({"method":"display","selector":{"path":model.0.join("demo/model.lua")}}).to_string()]);assert!(!out.status.success());
 assert_eq!(model.save("demo/model.lua",&source)["errors"],json!([]));assert_eq!(display(&model,"demo/model.lua"),before);
}

#[test]
fn d9_cached_return_keeps_its_live_name_when_a_consumer_is_replayed() {
 let provider="local tq=require('typeql');local ns=tq.namespace('core');ns.A=tq.dimension(tq.Number);ns.B=tq.dimension(tq.Number);tq.set_default_namespace(ns);ns.A:declare('value',tq.Number);ns.B:declare('value',tq.String);ns.Selected=ns.A;return ns.Selected";
 let consumer="local tq=require('typeql');local value=require('demo.provider');tq.use('core');local f=assert(io.open('executions','ab'));f:write('x');f:close();tq.namespace('out').Saved=value;return value";
 let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.consumer');return true"),("demo/provider.lua",provider),("demo/consumer.lua",consumer)]);assert_eq!(model.rebuild()["errors"],json!([]));
 assert!(model.command(&["owner","stop"]).status.success());
 let replay=model.save("demo/consumer.lua",&consumer.replace("write('x')","write('y')"));assert_eq!(replay["errors"],json!([]),"{}",replay["errors"]);
 let alias=replay["names"].as_array().unwrap().iter().find(|row|row[0]=="out"&&row[1]=="Saved").unwrap();assert_eq!(alias[2]["source"]["namespace"],"core");assert_eq!(alias[2]["source"]["name"],"Selected");
 let changed=model.save("demo/provider.lua",&provider.replace("ns.Selected=ns.A","ns.Selected=ns.B"));assert_eq!(changed["errors"],json!([]),"{}",changed["errors"]);
 assert_eq!(fs::read(model.0.join("executions")).unwrap(),b"xy");let shown=display(&model,"demo/consumer.lua");assert_eq!(column_names(&shown),vec!["value"]);assert_eq!(shown["columns"][0]["type"]["name"],"String");
}
