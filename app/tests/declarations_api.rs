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
