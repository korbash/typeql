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
const BASE:&str="local tq=require('typeql');local ns=tq.namespace('demo');ns.Item=tq.dimension(tq.Number);local Item=ns.Item;ns.a=tq.metric(Item,tq.Number);";
fn named(report:&Value,namespace:&str,name:&str)->String {
    report["names"].as_array().unwrap().iter().find(|row|row[0]==namespace&&row[1]==name).unwrap_or_else(||panic!("missing {namespace}.{name}: {}",report["errors"]))[2]["cell"].as_str().unwrap().to_owned()
}
#[test]
fn whole_file_use_before_and_after_expression_has_the_same_cell() {
    let before=format!("{BASE}ns.total=Item.a+1;tq.use('demo')");let after=format!("{BASE}tq.use('demo');ns.total=Item.a+1");
    let a=Model::new(&[("demo/model.lua",&before)]).rebuild();let b=Model::new(&[("demo/model.lua",&after)]).rebuild();
    assert_eq!(a["errors"],json!([]));assert_eq!(b["errors"],json!([]));assert_eq!(named(&a,"demo","a"),named(&b,"demo","a"));
    assert_eq!(named(&a,"demo","total"),named(&b,"demo","total"));
    assert!(a["names"].as_array().unwrap().iter().filter(|row|row[0]=="@project/file-scopes").count()==1);
}
#[test]
fn own_export_without_use_is_not_visible_and_equal_domains_have_no_priority() {
    let source=format!("{BASE}ns.total=Item.a+1");let report=Model::new(&[("demo/model.lua",&source)]).rebuild();
    assert!(report["errors"].to_string().contains("no metric a"),"{}",report["errors"]);
    let source=format!("{BASE}local other=tq.namespace('other');other.a=tq.metric(Item,tq.Number);tq.use('demo');tq.use('other');ns.total=Item.a+1");
    let report=Model::new(&[("demo/model.lua",&source)]).rebuild();assert!(report["errors"].to_string().contains("ambiguous metric a"),"{}",report["errors"]);assert!(report["errors"].as_array().unwrap().iter().any(|error|error["related"].as_array().is_some_and(|places|places.len()>=2)),"{}",report["errors"]);
}
#[test]
fn independent_virtual_declarations_conflict_but_alias_and_structural_cse_survive() {
    let source=format!("{BASE}ns.a=tq.metric(Item,tq.Number)");let report=Model::new(&[("demo/model.lua",&source)]).rebuild();assert!(report["errors"].to_string().contains("duplicate export demo.a"),"{}",report["errors"]);
    let source=format!("{BASE}tq.use('demo');local x=Item.a+1;ns.one=x;ns.two=x;ns.three=Item.a+1;local other=tq.namespace('other');other.a=ns.a");
    let report=Model::new(&[("demo/model.lua",&source)]).rebuild();assert_eq!(report["errors"],json!([]));assert_eq!(named(&report,"demo","one"),named(&report,"demo","two"));assert_eq!(named(&report,"demo","one"),named(&report,"demo","three"));assert_eq!(named(&report,"demo","a"),named(&report,"other","a"));
}
#[test]
fn top_level_use_checks_the_actual_frame_including_tail_calls_and_aliases() {
    let model=Model::new(&[]);
    for source in ["local tq=require('typeql');tq.use 'demo'","local tq=require('typeql');local use=tq.use;return use('demo')","local tq=require('typeql');local function f() tq.use('demo');return true end;local ok,e=pcall(f);assert(not ok and tostring(e):find('file top level',1,true))","local tq=require('typeql');local use=tq.use;local function f() return use('demo') end;local ok,e=pcall(f);assert(not ok and tostring(e):find('file top level',1,true))"] {
        let output=model.raw(source);assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
    }
}
#[test]
fn file_namespace_is_an_ordinary_global_namespace_with_dynamic_exports() {
    let source=format!("{BASE}tq.use('demo');local loc=tq.file_namespace();for i=1,3 do loc['share_'..i]=Item.a/i end;tq.use(loc);ns.answer=Item.share_2+1");
    let report=Model::new(&[("demo/model.lua",&source)]).rebuild();assert_eq!(report["errors"],json!([]));
    assert!(report["names"].as_array().unwrap().iter().any(|row|row[0]=="file:demo/model" && row[1]=="share_2"));
    let shifted=Model::new(&[("demo/model.lua",&format!("\n\n-- shifted\n{source}"))]).rebuild();
    assert_eq!(named(&report,"file:demo/model","share_2"),named(&shifted,"file:demo/model","share_2"));
}
#[test]
fn explicit_views_and_include_preserve_the_chosen_object() {
    let source=format!("{BASE}local other=tq.namespace('other');other.a=tq.metric(Item,tq.Number);tq.use(tq.ns('demo'):only{{'a'}}:suffix('_demo'));tq.use('other',{{rename={{a='a_other'}}}});local all=tq.namespace('all');all:include(tq.ns('demo'):only{{'a'}}:prefix('shared_'));tq.use('all');ns.one=Item.a_demo;ns.two=Item.a_other;ns.three=Item.shared_a");
    let report=Model::new(&[("demo/model.lua",&source)]).rebuild();assert_eq!(report["errors"],json!([]));
    assert_ne!(named(&report,"demo","a"),named(&report,"other","a"));
    let rows=report["names"].as_array().unwrap();
    // Reexport is a view fact, not copied metric candidates in all.a.
    assert!(!rows.iter().any(|row|row[0]=="all" && row[1]=="shared_a"));
    assert!(rows.iter().any(|row|row[0]=="all" && row[1].as_str().unwrap().starts_with("@include/")));
    assert!(!rows.iter().any(|row|matches!(row[0].as_str(),Some("all"|"demo"|"other"))&&row[1]=="*"),"direct namespace exports live only in Names");
}
#[test]
fn namespace_import_does_not_require_a_file_and_mutual_use_is_not_a_loading_cycle() {
    let common="local tq=require('typeql');local core=tq.namespace('core');core.Input=tq.dimension(tq.Number);return true";
    let left="local tq=require('typeql');tq.use('right');local core=tq.namespace('core');local left=tq.namespace('left');left.a=tq.metric(tq.import('core','Input'),tq.Number);return true";
    let right="local tq=require('typeql');tq.use('left');local right=tq.namespace('right');right.b=tq.metric(tq.import('core','Input'),tq.Number);return true";
    let model="local tq=require('typeql');require('demo.common');require('demo.left');require('demo.right');tq.use('left');tq.use('right');local User=tq.import('core','Input');local ns=tq.namespace('result');ns.total=User.a+User.b";
    let report=Model::new(&[("demo/model.lua",model),("demo/common.lua",common),("demo/left.lua",left),("demo/right.lua",right),("left.lua","error('namespace imported a file')"),("right.lua","error('namespace imported a file')"),("core.lua","error('namespace imported a file')")]).rebuild();
    assert_eq!(report["errors"],json!([]));let modules=report["attempt"]["modules"].as_array().unwrap();assert_eq!(modules.len(),4,"{modules:?}");
}
#[test]
fn a_helper_uses_its_definition_file_scope_including_tail_returns() {
    let helper="local tq=require('typeql');tq.use('foreign');local function read(x) return x.a end;return {read=read,loc=function() return tq.file_namespace() end}";
    let model=format!("{BASE}local foreign=tq.namespace('foreign');foreign.a=tq.metric(Item,tq.String);tq.use('demo');local helper=require('demo.helper');ns.answer=helper.read(Item);local loc=helper.loc();loc.saved=ns.answer");
    let report=Model::new(&[("demo/model.lua",&model),("demo/helper.lua",helper)]).rebuild();assert_eq!(report["errors"],json!([]));
    assert!(report["names"].as_array().unwrap().iter().any(|row|row[0]=="file:demo/helper"&&row[1]=="saved"));
    // The helper picks String from its source file, rather than caller Number.
    let raw=format!("{BASE}local foreign=tq.namespace('foreign');foreign.a=tq.metric(Item,tq.String);tq.use('demo');local helper=require('demo.helper');assert(tq.is_subtype(tq.type_of(helper.read(Item)),tq.String));assert(tq.is_subtype(tq.type_of(Item.a),tq.Number))");
    let output=Model::new(&[("demo/helper.lua",helper)]).raw(&raw);assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
}
#[test]
fn dot_only_api_rejects_named_local_signature_brackets_and_metric_calls() {
    let model=Model::new(&[]);
    let source=format!("{BASE}tq.use('demo');local ok=pcall(function() return Item[ns.a] end);assert(not ok);ok=pcall(function() return tq.metric(Item,'named',tq.Number) end);assert(not ok);local N=require('typeql.native');local bad=ns.a(Item);local errors=N.request{{operation='module_graph',method='diagnostics'}};assert(#errors>0 and errors[1].message:find('call',1,true));assert(tq.project==nil)");
    let output=model.raw(&source);assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
}
#[test]
fn nested_domains_conflict_until_import_names_are_distinct() {
    let model=Model::new(&[]);
    let source="local tq=require('typeql');local core=tq.namespace('core');core.User=tq.dimension(tq.Number);local User=core.User;core.Bot=tq.dimension(tq.Number,{parent=User});local Bot=core.Bot;local broad=tq.namespace('broad');local narrow=tq.namespace('narrow');broad.a=tq.metric(User,tq.Number);narrow.a=tq.metric(Bot,tq.String);tq.use('narrow');tq.use('broad');local expect=require('spec.native_support');expect.raises('ambiguous metric a',function() return Bot.a+1 end);expect.raises('ambiguous metric a',function() return User.a+1 end)";
    let output=model.raw(source);assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
    let renamed=source.replace("tq.use('narrow')","tq.use('narrow',{rename={a='bot_a'}})");
    let renamed=renamed.split("local expect=").next().unwrap().to_owned()+"assert(tq.is_subtype(tq.type_of(Bot.bot_a),tq.String));assert(tq.is_subtype(tq.type_of(User.bot_a),tq.String|nil));assert(not tq.is_subtype(tq.type_of(User.bot_a),tq.String));assert(tq.is_subtype(tq.type_of(User.a:round()),tq.Number))";
    let renamed=renamed+"core.Other=tq.dimension(tq.Number);local expect=require('spec.native_support');expect.raises('metric bot_a is not applicable',function() return core.Other.bot_a end)";
    let output=model.raw(&renamed);assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
}
#[test]
fn incomparable_domains_conflict_with_both_declaration_places() {
    let source="local tq=require('typeql');local core=tq.namespace('core');core.User=tq.dimension(tq.Number);local User=core.User;core.Left=tq.dimension(tq.Number,{parent=User});core.Right=tq.dimension(tq.Number,{parent=User});local a=tq.namespace('a');local b=tq.namespace('b');a.value=tq.metric(core.Left,tq.Number);b.value=tq.metric(core.Right,tq.String);tq.use('a');tq.use('b');local out=tq.namespace('out');out.answer=User.value";
    let report=Model::new(&[("demo/model.lua",source)]).rebuild();assert!(report["errors"].to_string().contains("ambiguous metric value"),"{}",report["errors"]);assert!(report["errors"].as_array().unwrap().iter().any(|error|error["related"].as_array().is_some_and(|places|places.len()>=2)),"{}",report["errors"]);
    // The visible binding conflict also precedes filtering out dimension values.
    let mixed=source.replace("a.value=tq.metric(core.Left,tq.Number)","a.value=tq.Number");let model=Model::new(&[("demo/model.lua",&mixed)]);let report=model.rebuild();let value=model.rpc("typeql/inspect",json!({"cell":named(&report,"out","answer")}));assert!(value["result"]["value"]["Error"].as_str().is_some_and(|cause|cause.contains("ambiguous metric value")),"{value}");

}
#[test]
fn same_namespace_virtual_dimensions_conflict_and_distinct_namespaces_remain_nominal() {
    let source="local tq=require('typeql');local ns=tq.namespace('demo');ns.User=tq.dimension(tq.Number);ns.User=tq.dimension(tq.Number)";
    let report=Model::new(&[("demo/model.lua",source)]).rebuild();assert!(report["errors"].to_string().contains("duplicate export demo.User"),"{}",report["errors"]);
    let source="local tq=require('typeql');local ns=tq.namespace('demo');local other=tq.namespace('other');ns.User=tq.dimension(tq.Number);other.User=tq.dimension(tq.Number);other.Alias=ns.User";
    let report=Model::new(&[("demo/model.lua",source)]).rebuild();assert_eq!(report["errors"],json!([]));assert_ne!(named(&report,"demo","User"),named(&report,"other","User"));assert_eq!(named(&report,"demo","User"),named(&report,"other","Alias"));
}
fn cycle_names(report:&Value,names:&[&str]) {
    let errors=report["errors"].to_string();assert!(errors.contains("cyclic metric names"),"{errors}");for name in names {assert!(errors.contains(name),"missing {name}: {errors}");}
    for name in names {assert!(report["names"].as_array().unwrap().iter().any(|row|row[0].as_str().unwrap().starts_with("@error/") && row[2]["metadata"]["name"]==*name),"no original metric diagnostic {name}: {errors}");}
}
#[test]
fn name_cycle_self_and_pair_are_original_operations_with_closed_chains_and_stable_cutoff() {
    for (body,names) in [("ns.a=Item.a+1",vec!["a"]),("ns.a=Item.b+1;ns.b=Item.a+1;ns.dependent=Item.a+2",vec!["a","b"])] {
        let source=format!("{BASE}tq.use('demo');{body}");
        // BASE.a is removed: independent virtual declarations may not be silently
        // replaced by an expression while constructing a recursive definition.
        let source=source.replace("ns.a=tq.metric(Item,tq.Number);","");
        let model=Model::new(&[("demo/model.lua",&source)]);let first=model.rebuild();cycle_names(&first,&names);
        let original=model.rpc("typeql/inspect",json!({"cell":named(&first,"demo",names[0])}));assert_eq!(original["formula"]["operation"],"binary","{original}");
        let second=model.rebuild();assert_eq!(first["revision"],second["revision"]);for name in &names {assert_eq!(named(&first,"demo",name),named(&second,"demo",name));}
        assert_eq!(second["attempt"]["modules_executed"],0,"{}",second["attempt"]);
        assert!(!first["errors"].to_string().contains("no metric"),"{}",first["errors"]);
    }
}
#[test]
fn name_cycle_long_and_fanout_components_diagnose_every_metric() {
    for (body,names) in [("ns.a=Item.b+1;ns.b=Item.c+1;ns.c=Item.a+1",vec!["a","b","c"]),("ns.a=Item.b+Item.c;ns.b=Item.d+1;ns.c=Item.d+2;ns.d=Item.a+1",vec!["a","b","c","d"])] {
        let source=format!("{BASE}tq.use('demo');{body}").replace("ns.a=tq.metric(Item,tq.Number);","");
        let report=Model::new(&[("demo/model.lua",&source)]).rebuild();cycle_names(&report,&names);
        assert!(report["errors"].as_array().unwrap().iter().any(|error|error["related"].as_array().is_some_and(|places|places.len()>=names.len())),"{}",report["errors"]);
    }
}
#[test]
fn hiding_a_nested_domain_collision_preserves_the_unique_broad_read() {
    let source="local tq=require('typeql');local ns=tq.namespace('demo');ns.User=tq.dimension(tq.Number);local User=ns.User;ns.Bot=tq.dimension(tq.Number,{parent=User});local Bot=ns.Bot;local broad=tq.namespace('broad');local narrow=tq.namespace('narrow');tq.use('broad');tq.use('narrow');broad.a=tq.metric(User,tq.Number);narrow.a=Bot.a+1;local out=tq.namespace('out');out.answer=User.a+1";
    let model=Model::new(&[("demo/model.lua",source)]);let report=model.rebuild();assert!(report["errors"].to_string().contains("ambiguous metric a"),"{}",report["errors"]);
    let repaired=model.save("demo/model.lua",&source.replace("tq.use('narrow')","tq.use('narrow',{hide={'a'}})"));assert_eq!(repaired["errors"],json!([]));
}
#[test]
fn namespace_map_receives_rust_transformed_names_after_only_hide_rename_prefix_suffix() {
    let source=format!("{BASE}ns.bad=tq.metric(Item,tq.String);local calls=0;tq.use('demo',{{only={{'a','bad'}},hide={{'bad'}},rename={{a='money'}},prefix='p_',suffix='_s',map=function(name) assert(name=='p_money_s');calls=calls+1;return name:upper() end}});assert(calls==1);ns.answer=Item.P_MONEY_S+1");
    let report=Model::new(&[("demo/model.lua",&source)]).rebuild();assert_eq!(report["errors"],json!([]));
}
const FOREIGN:&str="local tq=require('typeql');local core=tq.namespace('core');core.Input=tq.dimension(tq.Number);core.a=tq.metric(core.Input,tq.Number);return true";
fn module_cycle(report:&Value,modules:&[&str]) {
    assert!(report["errors"].to_string().contains("cyclic module barrier dependency"),"{}",report["errors"]);
    for module in modules {assert!(report["names"].as_array().unwrap().iter().any(|row|row[0]==format!("@error/{module}")),"no module diagnostic {module}: {}",report["errors"]);}
}
#[test]
fn module_barrier_own_unnamed_binary_fails_atomically_and_code_edit_recovers() {
    let bad="local tq=require('typeql');require('demo.provider');local Input=tq.import('core','Input');local ns=tq.namespace('own');local a=tq.metric(Input,tq.Number);ns.a=a;local value=a+1;local kind=tq.type_of(value);return true";
    let model=Model::new(&[("demo/model.lua",bad),("demo/provider.lua",FOREIGN)]);let report=model.rebuild();module_cycle(&report,&["demo.model"]);
    assert!(!report["names"].as_array().unwrap().iter().any(|row|row[0]=="own"&&row[1]=="a"),"own output survived: {}",report["names"]);
    let clean=bad.replace("local kind=tq.type_of(value);","");let recovered=model.save("demo/model.lua",&clean);assert_eq!(recovered["errors"],json!([]),"attempt={} names={}",recovered["attempt"],recovered["names"].as_array().unwrap().iter().filter(|row| row[0]=="own").cloned().collect::<Vec<_>>().len());assert!(recovered["names"].as_array().unwrap().iter().any(|row|row[0]=="own"&&row[1]=="a"));
}
#[test]
fn module_barrier_foreign_reexport_requires_a_free_key() {
    let source="local tq=require('typeql');require('demo.provider');local a=tq.import('core','a');local ns=tq.namespace('core');ns.a=a;local kind=tq.type_of(a+1);return true";
    let report=Model::new(&[("demo/model.lua",source),("demo/provider.lua",FOREIGN)]).rebuild();
    let errors=report["errors"].as_array().unwrap();assert_eq!(errors.len(),1,"{errors:?}");assert_eq!(errors[0]["message"],"duplicate export core.a");
    let places=errors[0]["related"].as_array().unwrap();assert_eq!(places.len(),2,"{places:?}");
    for path in ["demo/provider.lua","demo/model.lua"] {assert!(places.iter().any(|place|place["path"].as_str().is_some_and(|p|p.ends_with(path))&&place["line"]==1),"{places:?}");}

    let source="local tq=require('typeql');require('demo.provider');local a=tq.import('core','a');local own=tq.namespace('own');own.alias=a;tq.use('core');tq.use('own');local Input=tq.import('core','Input');local kind=tq.type_of(Input.a+1);return true";
    let report=Model::new(&[("demo/model.lua",source),("demo/provider.lua",FOREIGN)]).rebuild();assert_eq!(report["errors"],json!([]));assert_eq!(report["attempt"]["modules_executed"],2,"{}",report["attempt"]);assert_eq!(named(&report,"core","a"),named(&report,"own","alias"));
}
const TWO_DOMAINS:&str="local tq=require('typeql');local core=tq.namespace('core');core.D1=tq.dimension(tq.Number);core.D2=tq.dimension(tq.Number);core.base1=tq.metric(core.D1,tq.Number);core.base2=tq.metric(core.D2,tq.Number);return true";
fn structural_writer(domain:&str,read_domain:Option<&str>,name:&str,base:&str)->String {
    let read=read_domain.map(|domain|format!("local read={domain}:interface();")).unwrap_or_default();
    format!("local tq=require('typeql');local D1=tq.import('core','D1');local D2=tq.import('core','D2');tq.use('core');tq.use('out');{read}local ns=tq.namespace('out');ns.{name}={domain}.{base}*0+1;return true")
}
#[test]
fn module_barrier_mixed_structural_outputs_cycle_and_break_edge_recover_without_replay() {
    let left=structural_writer("D1",None,"a","base1");let right=structural_writer("D2",Some("D1"),"b","base2");
    let model=Model::new(&[("demo/model.lua","require('demo.common');require('demo.left');require('demo.right');return true"),("demo/common.lua",TWO_DOMAINS),("demo/left.lua",&left),("demo/right.lua",&right)]);
    assert_eq!(model.rebuild()["errors"],json!([]));
    let closing=structural_writer("D1",Some("D2"),"a","base1");let report=model.save("demo/left.lua",&closing);module_cycle(&report,&["demo.left","demo.right"]);
    assert!(!report["names"].as_array().unwrap().iter().any(|row|row[0]=="out"&&matches!(row[1].as_str(),Some("a"|"b"))),"outputs survived {}",report["names"]);
    assert!(report["attempt"]["modules_executed"].as_u64().unwrap()<=1,"self replay: {}",report["attempt"]);
    let recovered=model.save("demo/left.lua",&left);assert_eq!(recovered["errors"],json!([]));assert!(recovered["names"].as_array().unwrap().iter().any(|row|row[0]=="out"&&row[1]=="a"));assert!(recovered["names"].as_array().unwrap().iter().any(|row|row[0]=="out"&&row[1]=="b"));
}
#[test]
fn name_cycle_cross_module_break_edge_repairs_dependents_and_collects_rejections() {
    let common="local tq=require('typeql');local core=tq.namespace('core');core.Input=tq.dimension(tq.Number);return true";
    let left="local tq=require('typeql');local Input=tq.import('core','Input');local ns=tq.namespace('cycle');tq.use('cycle');ns.a=Input.b+1;return true";
    let right="local tq=require('typeql');local Input=tq.import('core','Input');local ns=tq.namespace('cycle');tq.use('cycle');ns.b=Input.a+1;return true";
    let dependent="local tq=require('typeql');local Input=tq.import('core','Input');local ns=tq.namespace('dependent');tq.use('cycle');ns.value=Input.a+2;return true";
    let model=Model::new(&[("demo/model.lua","require('demo.common');require('demo.left');require('demo.right');require('demo.dependent');return true"),("demo/common.lua",common),("demo/left.lua",left),("demo/right.lua",right),("demo/dependent.lua",dependent)]);
    let first=model.rebuild();cycle_names(&first,&["a","b"]);for module in ["demo.left","demo.right","demo.dependent"] {assert!(first["names"].as_array().unwrap().iter().any(|row|row[0]==format!("@error/{module}")),"{}",first["errors"]);}
    let old=named(&first,"cycle","a");let fixed=right.replace("Input.a+1","tq.metric(Input,tq.Number)");let report=model.save("demo/right.lua",&fixed);assert_eq!(report["errors"],json!([]));assert_ne!(old,named(&report,"cycle","a"));
    assert!(model.rpc("typeql/inspect",json!({"cell":old})).is_null(),"rejected cell still rooted after ordinary repair");
}
#[test]
fn module_barrier_single_closing_read_diagnoses_the_whole_fanout_component() {
    let common=(1..=4).fold(String::from("local tq=require('typeql');local core=tq.namespace('core');"),|s,i|format!("{s}core.D{i}=tq.dimension(tq.Number);core.base{i}=tq.metric(core.D{i},tq.Number);"));
    let writer=|i,reads:&[u32],name:&str| {
        let mut s=String::from("local tq=require('typeql');local out=tq.namespace('out');tq.use('out');tq.use('core');");
        for n in 1..=4 {s.push_str(&format!("local D{n}=tq.import('core','D{n}');"));}
        for n in reads {s.push_str(&format!("local read{n}=D{n}:interface();"));}
        format!("{s}out.{name}=D{i}.base{i}*0+1;return true")
    };
    let initial=writer(1,&[],"a");let left=writer(2,&[1],"b1");let right=writer(3,&[1],"b2");let join=writer(4,&[2,3],"c");
    let model=Model::new(&[("demo/model.lua","require('demo.common');require('demo.writer');require('demo.left');require('demo.right');require('demo.join');return true"),("demo/common.lua",&common),("demo/writer.lua",&initial),("demo/left.lua",&left),("demo/right.lua",&right),("demo/join.lua",&join)]);
    assert_eq!(model.rebuild()["errors"],json!([]));
    let report=model.save("demo/writer.lua",&writer(1,&[4],"a"));module_cycle(&report,&["demo.writer","demo.left","demo.right","demo.join"]);
    assert_eq!(report["attempt"]["modules"],json!(["demo.writer"]),"one closing edge diagnoses the already observed component without Lua replay");
    assert!(!report["names"].as_array().unwrap().iter().any(|row|row[0]=="out"&&matches!(row[1].as_str(),Some("a"|"b1"|"b2"|"c"))));
    // Retrying a failed closing writer must retain every participant's error
    // and recovery subscriptions, even as its significant body changes.
    for value in [2,3] {
        let closing=writer(1,&[4],"a").replace("*0+1",&format!("*0+{value}"));
        let repeated=model.save("demo/writer.lua",&closing);
        module_cycle(&repeated,&["demo.writer","demo.left","demo.right","demo.join"]);
        assert!(!repeated["names"].as_array().unwrap().iter().any(|row|row[0]=="out"&&matches!(row[1].as_str(),Some("a"|"b1"|"b2"|"c"))),"republication leaked partial outputs: {}",repeated["attempt"]);
        let unchanged=model.rebuild();module_cycle(&unchanged,&["demo.writer","demo.left","demo.right","demo.join"]);
        assert_eq!(unchanged["attempt"]["modules_executed"],0,"failed modules replayed without external input: {}",unchanged["attempt"]);
    }
    let partial=model.save("demo/left.lua",&writer(2,&[],"b1"));module_cycle(&partial,&["demo.writer","demo.right","demo.join"]);
    let recovered=model.save("demo/writer.lua",&initial);assert_eq!(recovered["errors"],json!([]));for name in ["a","b1","b2","c"] {named(&recovered,"out",name);}
}
#[test]
fn module_barrier_consumed_retiring_own_metric_is_not_erased_by_cleanup() {
    let first="local tq=require('typeql');local D1=tq.import('core','D1');local ns=tq.namespace('out');ns.a=tq.metric(D1,tq.Number);return true";
    let later="local tq=require('typeql');local D1=tq.import('core','D1');local D2=tq.import('core','D2');tq.use('out');tq.use('core');local found=false;for _,e in ipairs(D1:interface().metrics) do if e.name=='a' then found=true end end;local ns=tq.namespace('out');ns.branch=D2.base2*0+(found and 1 or 2);return true";
    let model=Model::new(&[("demo/model.lua","require('demo.common');require('demo.reader');return true"),("demo/common.lua",TWO_DOMAINS),("demo/reader.lua",first)]);assert_eq!(model.rebuild()["errors"],json!([]));
    let report=model.save("demo/reader.lua",later);module_cycle(&report,&["demo.reader"]);assert_eq!(report["attempt"]["modules"],json!(["demo.reader"]));assert!(!report["names"].as_array().unwrap().iter().any(|row|row[0]=="out"&&matches!(row[1].as_str(),Some("a"|"branch"))));
}
#[test]
fn module_barrier_same_read_external_candidate_change_recovers_and_late_writer_reexecutes() {
    for own in [false,true] {
        let declaration=if own {"if not external then ns.own=tq.metric(D1,tq.Number) end;"}else{"ns.seen=D2.base2*0+(external and 2 or 1);"};
        let reader=format!("local tq=require('typeql');local D1=tq.import('core','D1');local D2=tq.import('core','D2');tq.use('core');tq.use('out');local external=false;for _,e in ipairs(D1:interface().metrics) do if e.name=='external' then external=true end end;local f=assert(io.open('branches','ab'));f:write(external and '2' or '1');f:close();local ns=tq.namespace('out');{declaration}return true");
        let writer="local tq=require('typeql');local ns=tq.namespace('out');ns.external=tq.metric(tq.import('core','D1'),tq.Number);return true";
        let initial=if own {"return true"}else{writer};let model=Model::new(&[("demo/model.lua","require('demo.common');require('demo.reader');require('demo.writer');return true"),("demo/common.lua",TWO_DOMAINS),("demo/reader.lua",&reader),("demo/writer.lua",initial)]);
        let first=model.rebuild();if own {module_cycle(&first,&["demo.reader"]);let report=model.save("demo/writer.lua",writer);assert_eq!(report["errors"],json!([]),"same failed read must retain its external repair subscriptions");}else {assert_eq!(first["errors"],json!([]));named(&first,"out","seen");}
        assert_eq!(fs::read(model.0.join("branches")).unwrap(),b"12","only an external writer causes the reader's second Lua execution");
    }
}
#[test]
fn owner_only_raw_binary_barrier_remains_supported() {
    let model=Model::new(&[]);let output=model.raw("local tq=require('typeql');local ns=tq.namespace('raw');ns.Input=tq.dimension(tq.Number);local a=tq.metric(ns.Input,tq.Number);ns.a=a;local value=a+1;assert(tq.type_of(value)==tq.Number)");assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
}
#[test]
fn late_file_use_after_actual_barrier_cannot_replay_a_stale_lua_branch() {
    // The late import adds a distinct visible name: this tests changed barrier
    // observations, independently of the unique-name collision diagnostic.
    let provider=format!("{FOREIGN};local other=tq.namespace('other');other.external=tq.metric(core.Input,tq.Number);local alias=tq.namespace('alias');alias.a=core.a").replace(";return true;",";");
    let prefix="local tq=require('typeql');require('demo.provider');local Input=tq.import('core','Input');tq.use('core');local view=Input:interface();local count=#view.metrics;";
    let clean=format!("{prefix}tq.use('core');return true");let model=Model::new(&[("demo/model.lua",&clean),("demo/provider.lua",&provider)]);assert_eq!(model.rebuild()["errors"],json!([]));
    let equivalent=format!("{prefix}tq.use('alias');return true");let same=model.save("demo/model.lua",&equivalent);assert_eq!(same["errors"],json!([]));assert_eq!(same["attempt"]["modules"],json!(["demo.model"]));
    let changed=format!("{prefix}tq.use('other');return true");let report=model.save("demo/model.lua",&changed);module_cycle(&report,&["demo.model"]);assert_eq!(report["attempt"]["modules"],json!(["demo.model"]),"file-wide imports cannot trigger self replay after an already consumed barrier");
}
// These preserve the former project/factory fixtures' goals through the file
// namespace contract. The implicit declaring module is a canonical memo argument
// (§3.1/§4.3); two callers execute twice while structural formulas still CSE.
fn call_roots(report:&Value)->Vec<Value> {report["names"].as_array().unwrap().iter().filter(|row|row[0].as_str().is_some_and(|ns|ns.starts_with("@project/calls/"))&&row[2]["metadata"]["kind"]=="call-output").cloned().collect()}
#[test]
fn namespace_memo_canonical_arguments_recreate_collected_nominal_results() {
    let declare="local tq=require('typeql');return function(Input,kind) local f=assert(io.open('calls','ab'));f:write('x');f:close();local ns=tq.namespace('memo');local a=tq.metric(Input,kind=='integer' and tq.Integer or tq.Number);ns.a=a;return a end";
    let caller=|kind|format!("local tq=require('typeql');local Input=tq.import('core','Input');require('demo.declare')(Input,'{kind}');return true");
    let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.caller');return true"),("demo/provider.lua",FOREIGN),("demo/declare.lua",declare),("demo/caller.lua",&caller("number"))]);
    let first=model.rebuild();assert_eq!(first["errors"],json!([]));let original=named(&first,"memo","a");let number=model.rpc("typeql/inspect",json!({"cell":original}));assert_eq!(number["result"]["type"]["Metric"]["result"],json!({"Base":{"Builtin":"Number"}}));
    let second=model.save("demo/caller.lua",&caller("integer"));assert_eq!(second["errors"],json!([]));let integer=named(&second,"memo","a");assert_ne!(integer,original);assert!(model.rpc("typeql/inspect",json!({"cell":original})).is_null());
    let third=model.save("demo/caller.lua",&caller("number"));assert_eq!(third["errors"],json!([]));assert_eq!(named(&third,"memo","a"),original);assert_eq!(fs::read(model.0.join("calls")).unwrap(),b"xxx","number, integer, then the collected number result each execute once");
}
#[test]
fn namespace_memo_structural_cse_keeps_both_caller_roots_until_last_removal() {
    let factory="local tq=require('typeql');tq.use('core');return function(Input) local f=assert(io.open('calls','ab'));f:write('x');f:close();return Input.a+1 end";
    let caller=|name|format!("local tq=require('typeql');local Input=tq.import('core','Input');local value=require('demo.factory')(Input);local ns=tq.namespace('out');ns.{name}=value;return true");
    let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.left');require('demo.right');return true"),("demo/provider.lua",FOREIGN),("demo/factory.lua",factory),("demo/left.lua",&caller("left")),("demo/right.lua",&caller("right"))]);
    let first=model.rebuild();assert_eq!(first["errors"],json!([]));assert_eq!(fs::read(model.0.join("calls")).unwrap(),b"xx");assert_eq!(named(&first,"out","left"),named(&first,"out","right"));let cell=named(&first,"out","right");let roots=call_roots(&first);assert_eq!(roots.len(),2);assert_ne!(roots[0][0],roots[1][0]);assert_eq!(roots[0][2]["cell"],roots[1][2]["cell"]);
    let second=model.save("demo/left.lua","return true");assert_eq!(second["errors"],json!([]));assert_eq!(call_roots(&second).len(),1);assert!(!model.rpc("typeql/inspect",json!({"cell":cell})).is_null());
    let last=model.save("demo/right.lua","return true");assert_eq!(last["errors"],json!([]));assert!(call_roots(&last).is_empty());let retired=model.rpc("typeql/inspect",json!({"cell":cell}));assert!(retired.is_null(),"last caller left roots: {retired}");assert_eq!(fs::read(model.0.join("calls")).unwrap(),b"xx");
}
#[test]
fn namespace_memo_retained_second_caller_does_not_retain_the_first_nominal() {
    let declare="local tq=require('typeql');return function(namespace,kind) local f=assert(io.open('calls','ab'));f:write('x');f:close();local ns=tq.namespace(namespace);ns[kind]=tq.dimension(tq.Number);local a=tq.metric(ns[kind],kind=='IntegerItem' and tq.Integer or tq.Number);ns.a=a;return a end";
    let caller=|ns,kind|format!("require('demo.declare')('{ns}','{kind}');return true");
    let model=Model::new(&[("demo/model.lua","require('demo.left');require('demo.right');return true"),("demo/declare.lua",declare),("demo/left.lua",&caller("left","NumberItem")),("demo/right.lua",&caller("right","NumberItem"))]);let first=model.rebuild();assert_eq!(first["errors"],json!([]));let left=named(&first,"left","a");let right=named(&first,"right","a");assert_ne!(left,right,"independent namespace declarations are nominally distinct");
    let second=model.save("demo/left.lua",&caller("left","IntegerItem"));assert_eq!(second["errors"],json!([]));let integer=named(&second,"left","a");assert_ne!(integer,left);assert!(model.rpc("typeql/inspect",json!({"cell":left})).is_null());let retained=model.rpc("typeql/inspect",json!({"cell":right}));assert!(retained["users"].as_array().unwrap().iter().any(|user|user["Name"]["declared_by"]=="demo.right"&&user["Name"]["key"]["namespace"].as_str().is_some_and(|ns|ns.starts_with("@project/calls/"))));
    let last=model.save("demo/left.lua",&caller("left","NumberItem"));assert_eq!(last["errors"],json!([]));assert_eq!(named(&last,"left","a"),left);assert_eq!(named(&last,"right","a"),right);assert!(model.rpc("typeql/inspect",json!({"cell":integer})).is_null());assert_eq!(fs::read(model.0.join("calls")).unwrap(),b"xxxx","left.Number + right.Number + left.Integer + recreated left.Number, one execution for each actual key lifetime");
}
#[test]
fn namespace_barrier_null_metadata_and_nil_return_slots_keep_the_nonnull_type() {
    let factory="local tq=require('typeql');tq.use('core');return function(Input) for _,e in ipairs(Input:interface().metrics) do if e.name=='a' then return e.metric,nil,{metric=e.metric,flag=false},nil end end;error('missing a') end";
    let caller="local tq=require('typeql');local Input=tq.import('core','Input');local values=table.pack(require('demo.factory')(Input));assert(values.n==4 and values[2]==nil and values[4]==nil and values[3].flag==false and values[1]==values[3].metric);assert(tq.type_of(values[1])==tq.Number);return true";
    let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.caller');return true"),("demo/provider.lua",FOREIGN),("demo/factory.lua",factory),("demo/caller.lua",caller)]);assert_eq!(model.rebuild()["errors"],json!([]));
}
#[test]
fn namespace_mid_module_foreign_barrier_keeps_early_published_and_not_yet_republished_outputs() {
    let provider="local tq=require('typeql');local Input=tq.import('core','Input');local ns=tq.namespace('provider');ns.Item=tq.dimension(tq.Number);local Item=ns.Item;ns.a=tq.metric(Item,tq.Number);tq.use('core');local foreign=Input:interface();ns.b=tq.metric(Item,tq.Number);return true";
    let consumer="local tq=require('typeql');tq.use('provider');local Item=tq.import('provider','Item');local f=assert(io.open('calls','ab'));f:write('x');f:close();tq.namespace('out').total=Item.b+1;return true";
    let model=Model::new(&[("demo/model.lua","require('demo.input');require('demo.provider');require('demo.consumer');return true"),("demo/input.lua",FOREIGN),("demo/provider.lua",provider),("demo/consumer.lua",consumer)]);let first=model.rebuild();assert_eq!(first["errors"],json!([]));let total=named(&first,"out","total");let second=model.save("demo/provider.lua",&provider.replace("ns.a=tq.metric(Item,tq.Number)","ns.a=tq.metric(Item,tq.Integer)"));assert_eq!(second["errors"],json!([]));assert_eq!(named(&second,"out","total"),total);assert_eq!(fs::read(model.0.join("calls")).unwrap(),b"x","foreign barrier must not expose the temporary absence of b");
}
#[test]
fn namespace_memo_presentation_tracks_current_source_without_changing_identity() {
    let declare="local tq=require('typeql')\nreturn function(Input)\nlocal f=assert(io.open('calls','ab'));f:write('x');f:close()\nlocal ns=tq.namespace('memo');local a=tq.metric(Input,tq.Number,{doc='old documentation'});ns.a=a;return a\nend";
    let caller="local tq=require('typeql');require('demo.declare')(tq.import('core','Input'));return true";
    let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.caller');return true"),("demo/provider.lua",FOREIGN),("demo/declare.lua",declare),("demo/caller.lua",caller)]);let first=model.rebuild();assert_eq!(first["errors"],json!([]));let original=named(&first,"memo","a");let moved=format!("-- moved\n\n--- presentation comment\n{declare}");assert_eq!(model.save("demo/declare.lua",&moved)["errors"],json!([]));let stopped=model.command(&["owner","stop"]);assert!(stopped.status.success());let report=model.save("demo/caller.lua",&format!("local marker=1;{caller}"));assert_eq!(report["errors"],json!([]));assert_eq!(named(&report,"memo","a"),original);let public=model.rpc("typeql/inspect",json!({"namespace":"memo","name":"a"}));assert_eq!(public[0]["location"]["line"],7);assert_eq!(fs::read(model.0.join("calls")).unwrap(),b"x");
    let updated=moved.replace("old documentation","current documentation");assert_eq!(model.save("demo/declare.lua",&updated)["errors"],json!([]));let report=model.save("demo/caller.lua",&format!("local marker=2;{caller}"));assert_eq!(report["errors"],json!([]));assert_eq!(named(&report,"memo","a"),original);let public=report["names"].as_array().unwrap().iter().find(|row|row[0]=="memo"&&row[1]=="a").unwrap();assert_eq!(public[2]["metadata"]["doc"],"current documentation");assert_eq!(fs::read(model.0.join("calls")).unwrap(),b"xx");
}
#[test]
fn namespace_memo_replayed_helper_declaration_still_causes_its_actual_owners_barrier_cycle() {
    let helper="local tq=require('typeql');return function(Input) local f=assert(io.open('calls','ab'));f:write('x');f:close();local a=tq.metric(Input,tq.Number);tq.namespace('own').a=a;return a end";
    let clean="local tq=require('typeql');local Input=tq.import('core','Input');local a=require('demo.helper')(Input);return true";
    let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.reader');return true"),("demo/provider.lua",FOREIGN),("demo/helper.lua",helper),("demo/reader.lua",clean)]);assert_eq!(model.rebuild()["errors"],json!([]));let report=model.save("demo/reader.lua",&clean.replace("return true","local kind=tq.type_of(a+1);return true"));module_cycle(&report,&["demo.reader"]);assert!(!report["names"].as_array().unwrap().iter().any(|row|row[0]=="own"&&row[1]=="a"));assert_eq!(fs::read(model.0.join("calls")).unwrap(),b"x","the barrier must recognize the real declaration after a memo hit");
}
#[test]
fn namespace_saved_provider_substitution_repairs_original_errors_without_consumer_lua() {
    let provider=FOREIGN.replace("core.a=tq.metric(core.Input,tq.Number)","core.a=tq.metric(core.Input,tq.String)");
    let consumer="local tq=require('typeql');tq.use('core');local Input=tq.import('core','Input');local f=assert(io.open('calls','ab'));f:write('x');f:close();local ns=tq.namespace('out');ns.a=Input.a+1;ns.dependent=ns.a+1;return true";
    let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.consumer');return true"),("demo/provider.lua",&provider),("demo/consumer.lua",consumer)]);let first=model.rebuild();assert!(!first["errors"].as_array().unwrap().is_empty());let original=named(&first,"out","a");let bad=model.rpc("typeql/inspect",json!({"cell":original}));assert_eq!(bad["formula"]["operation"],"binary");let dependent=model.rpc("typeql/inspect",json!({"cell":named(&first,"out","dependent")}));assert_eq!(dependent["result"]["value"]["Error"],bad["result"]["value"]["Error"]);
    let report=model.save("demo/provider.lua",FOREIGN);assert_eq!(report["errors"],json!([]));assert_ne!(named(&report,"out","a"),original);assert!(model.rpc("typeql/inspect",json!({"cell":original})).is_null());assert_eq!(fs::read(model.0.join("calls")).unwrap(),b"x","ordinary Name substitution repairs downstream original operations without Lua");
}
#[test]
fn namespace_disjoint_own_publication_keeps_the_same_observed_read_without_lua_replay() {
    let reader="local tq=require('typeql');tq.use('core');tq.use('out');local D1=tq.import('core','D1');local D2=tq.import('core','D2');local read=D1:interface();local f=assert(io.open('calls','ab'));f:write('x');f:close();tq.namespace('out').seen=D2.base2*0+1;return true";
    let model=Model::new(&[("demo/model.lua","require('demo.common');require('demo.reader');return true"),("demo/common.lua",TWO_DOMAINS),("demo/reader.lua",reader)]);let report=model.rebuild();assert_eq!(report["errors"],json!([]));assert_eq!(fs::read(model.0.join("calls")).unwrap(),b"x","adding an own disjoint Name changes only the checked inventory, not the observed result");
}

#[test]
fn same_namespace_different_domains_are_rejected_and_first_binding_survives() {
    let source="local tq=require('typeql');local ns=tq.namespace('demo');ns.User=tq.dimension(tq.Number);ns.Other=tq.dimension(tq.Number);ns.a=tq.metric(ns.User,tq.Number);ns.a=tq.metric(ns.Other,tq.String);return true";
    let report=Model::new(&[("demo/model.lua",source)]).rebuild();assert!(report["errors"].to_string().contains("duplicate export demo.a"),"{}",report["errors"]);
    assert!(report["errors"].as_array().unwrap().iter().any(|error|error["related"].as_array().is_some_and(|places|places.len()==2)),"{}",report["errors"]);
}
#[test]
fn shared_unused_scope_conflicts_belong_to_both_readers_and_repair_without_replay() {
    let base="local tq=require('typeql');local core=tq.namespace('core');core.User=tq.dimension(tq.Number);core.Other=tq.dimension(tq.Number);local a=tq.namespace('a');a.value=tq.metric(core.User,tq.Number);a.good=tq.metric(core.User,tq.Number);local b=tq.namespace('b');b.other=tq.metric(core.Other,tq.String);return true";
    let reader="local tq=require('typeql');tq.use('a');tq.use('b');local User=tq.import('core','User');tq.file_namespace().good=User.good;return true";
    let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.left');require('demo.right');return true"),("demo/provider.lua",base),("demo/left.lua",reader),("demo/right.lua",reader)]);
    let first=model.rebuild();assert_eq!(first["errors"],json!([]));
    let scopes=|report:&Value| report["names"].as_array().unwrap().iter().filter(|row|row[0]=="@project/file-scopes" && (row[1].as_str().unwrap().ends_with("left.lua")||row[1].as_str().unwrap().ends_with("right.lua"))).map(|row|row[2]["cell"].clone()).collect::<Vec<_>>();
    let shared=scopes(&first);assert_eq!(shared.len(),2);assert_eq!(shared[0],shared[1]);
    let bad=base.replace("b.other=","b.value=");let conflict=model.save("demo/provider.lua",&bad);
    for module in ["demo.left","demo.right"] {assert!(conflict["names"].as_array().unwrap().iter().any(|row|row[0]==format!("@error/{module}")),"{}",conflict["errors"]);}
    assert!(conflict["errors"].to_string().contains("ambiguous metric value"),"{}",conflict["errors"]);
    for namespace in ["file:demo/left","file:demo/right"] {
        let good=model.rpc("typeql/inspect",json!({"cell":named(&conflict,namespace,"good")}));assert!(good["result"]["value"].get("Error").is_none(),"unrelated name inherited Scope error: {good}");
    }
    let check=model.command(&["check"]);assert!(!check.status.success());assert!(String::from_utf8_lossy(&check.stdout).contains("ambiguous metric value"));
    let repaired=model.save("demo/provider.lua",base);assert_eq!(repaired["errors"],json!([]));assert_eq!(scopes(&repaired),shared);
    for namespace in ["file:demo/left","file:demo/right"] {
        let good=model.rpc("typeql/inspect",json!({"cell":named(&repaired,namespace,"good")}));assert!(good["formula"]["inputs"].as_array().unwrap().contains(&json!({"Cell":shared[0]})),"member retained an obsolete erroneous Scope input: {good}");
    }
    let executed=repaired["attempt"]["modules"].as_array().unwrap();
    for reader in ["demo.left","demo.right"] {assert!(!executed.contains(&json!(reader)),"Scope and members repair through graph substitution without reader Lua: {executed:?}");}
    let body=base.replace("tq.String","tq.Number");let unchanged=model.save("demo/provider.lua",&body);assert_eq!(unchanged["errors"],json!([]));assert_eq!(scopes(&unchanged),shared);
    let extra=body.replace("return true","b.unique=tq.Number;return true");let new_name=model.save("demo/provider.lua",&extra);assert_eq!(new_name["errors"],json!([]));assert_eq!(scopes(&new_name),shared);
}

// Read exact type text through the production renderer. Backticks delimit the
// same label whether it has a declaration navigation link or not.
fn hover_type(model: &Model, path: &str, source: &str, needle: &str) -> (String, String) {
    let offset=source.find(needle).unwrap()+needle.len()-1;
    let prefix=&source[..offset];
    let reply=model.rpc("textDocument/hover",json!({"textDocument":{"uri":typeql_lsp::platform::file_uri(&model.0.join(path))},"position":{"line":prefix.matches('\n').count(),"character":prefix.rsplit('\n').next().unwrap().len()}}));
    let text=reply["contents"]["value"].as_str().unwrap_or_else(||panic!("missing hover: {reply}"));
    (text.split('`').nth(1).unwrap().to_owned(),text.to_owned())
}
#[test]
fn saved_visible_type_aliases_choose_shortest_then_lexical_and_share_completion_context() {
    let source="local tq=require('typeql')\nlocal ns=tq.namespace('demo')\nns.LongName=tq.dimension(tq.Number)\nns.ZZ=ns.LongName;ns.AA=ns.LongName;ns.Longer=ns.LongName\nns.value=tq.metric(ns.LongName,ns.LongName)\ntq.use('demo',{hide={'LongName'}})\nlocal item=ns.LongName\nlocal read=item.value\nreturn true\n";
    let model=Model::new(&[("demo/model.lua",source)]);let report=model.rebuild();assert_eq!(report["errors"],json!([]));
    assert_eq!(named(&report,"demo","LongName"),named(&report,"demo","AA"));
    assert_eq!(hover_type(&model,"demo/model.lua",source,"ns.LongName").0,"AA");
    let (label,text)=hover_type(&model,"demo/model.lua",source,"item.value");assert_eq!(label,"AA");
    assert_eq!(text.split("**Domain:** ").nth(1).unwrap().lines().next().unwrap().split('`').filter(|s|*s=="AA").count(),2,"{text}");
    let line=source.lines().position(|line|line.contains("local read=")).unwrap();
    let completion=model.rpc("textDocument/completion",json!({"textDocument":{"uri":typeql_lsp::platform::file_uri(&model.0.join("demo/model.lua"))},"position":{"line":line,"character":"local read=item.".len()}}));
    assert_eq!(completion["items"].as_array().unwrap().iter().find(|item|item["label"]=="value").unwrap()["detail"],"AA · full · demo.value");
    let before=model.rpc("typeql/inspect",json!({"cell":named(&report,"demo","value")}));
    for _ in 0..3 {assert_eq!(hover_type(&model,"demo/model.lua",source,"item.value").0,"AA");}
    assert_eq!(model.rpc("typeql/inspect",json!({"cell":named(&report,"demo","value")})),before);
    let unchanged=model.rebuild();assert_eq!(unchanged["attempt"]["modules_executed"],0);assert_eq!(unchanged["attempt"]["new_cells"],0);
}
#[test]
fn saved_type_alias_views_and_provider_edits_read_current_names_without_lua_on_requests() {
    let provider="local tq=require('typeql');local ns=tq.namespace('types');ns.LongName=tq.dimension(tq.Number);ns.Alias=ns.LongName;return true";
    let source="local tq=require('typeql')\nlocal f=assert(io.open('calls','ab'));f:write('x');f:close()\ntq.use('types',{only={'Alias'},rename={Alias='Visible'}})\nlocal ns=tq.namespace('demo')\nassert(select('#',tq.import('types','LongName'))==1);ns.field=tq.metric(tq.import('types','LongName'),tq.import('types','LongName'))\nreturn true\n";
    let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.consumer');return true"),("demo/consumer.lua",source),("demo/provider.lua",provider)]);assert_eq!(model.rebuild()["errors"],json!([]));
    assert_eq!(hover_type(&model,"demo/consumer.lua",source,"ns.field").0,"Visible");
    let renamed=source.replace("Alias='Visible'","Alias='V'");assert_eq!(model.save("demo/consumer.lua",&renamed)["errors"],json!([]));
    assert_eq!(hover_type(&model,"demo/consumer.lua",&renamed,"ns.field").0,"V");
    let changed=provider.replace("ns.Alias=ns.LongName","ns.Alias=tq.String");assert_eq!(model.save("demo/provider.lua",&changed)["errors"],json!([]));
    assert_eq!(hover_type(&model,"demo/consumer.lua",&renamed,"ns.field").0,"LongName");
    assert_eq!(fs::read(model.0.join("calls")).unwrap(),b"xx","initial load and saved consumer rename; provider alias edits and reader requests do not replay consumer Lua");
    let unchanged=model.rebuild();assert_eq!(unchanged["attempt"]["modules_executed"],0);assert_eq!(unchanged["attempt"]["new_cells"],0);
}
#[test]
fn saved_type_aliases_do_not_replace_exact_subtypes_or_use_hidden_exports() {
    let source="local tq=require('typeql')\nlocal ns=tq.namespace('demo')\nns.Wide=tq.dimension(tq.Number)\nns.Narrow=tq.dimension(tq.Number,{parent=ns.Wide})\nns.X=ns.Wide\nns.value=tq.metric(ns.Wide,ns.Narrow)\ntq.use('demo',{only={'X','Narrow'}})\nreturn true\n";
    let model=Model::new(&[("demo/model.lua",source)]);assert_eq!(model.rebuild()["errors"],json!([]));
    let (label,text)=hover_type(&model,"demo/model.lua",source,"ns.value");assert_eq!(label,"Narrow");assert!(text.contains("**Domain:** [`X`]"),"{text}");
    let plain="local tq=require('typeql')\nlocal ns=tq.namespace('demo')\nns.Input=tq.dimension(tq.Number);ns.Boolean=tq.Bool\nns.flag=tq.metric(ns.Input,tq.Bool)\nreturn true\n";
    let model=Model::new(&[("demo/model.lua",plain)]);assert_eq!(model.rebuild()["errors"],json!([]));assert_eq!(hover_type(&model,"demo/model.lua",plain,"ns.flag").0,"false | true");
    let visible=plain.replace("return true","tq.use('demo',{only={'Boolean'}});return true");assert_eq!(model.save("demo/model.lua",&visible)["errors"],json!([]));assert_eq!(hover_type(&model,"demo/model.lua",&visible,"ns.flag").0,"Boolean");
    let hidden=visible.replace("only={'Boolean'}","hide={'Boolean'}");assert_eq!(model.save("demo/model.lua",&hidden)["errors"],json!([]));assert_eq!(hover_type(&model,"demo/model.lua",&hidden,"ns.flag").0,"false | true");
}
#[test]
fn saved_type_aliases_format_exact_nullable_and_shortest_union_covers() {
    let source="local tq=require('typeql')\nlocal ns=tq.namespace('demo')\nns.Input=tq.dimension(tq.Number);ns.A=tq.String;ns.B=tq.Number;ns.C=tq.Time;ns.D=tq.Duration;ns.N=tq.type_of(nil)\nns.Good=tq.String|tq.Number|tq.Time\nns.AB=tq.String|tq.Number;ns.BC=tq.Number|tq.Time;ns.CD=tq.Time|tq.Duration\nns.nullable=tq.metric(ns.Input,tq.String|tq.Number|tq.Time|nil)\nns.narrow=tq.metric(ns.Input,tq.String|tq.Number)\nns.all=tq.metric(ns.Input,tq.String|tq.Number|tq.Time|tq.Duration)\ntq.use('demo',{only={'A','B','C','D','N','Good'}})\nreturn true\n";
    let model=Model::new(&[("demo/model.lua",source)]);let first=model.rebuild();assert_eq!(first["errors"],json!([]));
    assert_eq!(hover_type(&model,"demo/model.lua",source,"ns.nullable").0,"Good | N");
    assert_eq!(hover_type(&model,"demo/model.lua",source,"ns.narrow").0,"A | B");
    let expanded=source.replace("'N','Good'","'N'");assert_eq!(model.save("demo/model.lua",&expanded)["errors"],json!([]));
    assert_eq!(hover_type(&model,"demo/model.lua",&expanded,"ns.nullable").0,"A | B | C | N");
    let covered=source.replace("'A','B','C','D','N','Good'","'AB','BC','CD'");assert_eq!(model.save("demo/model.lua",&covered)["errors"],json!([]));
    assert_eq!(hover_type(&model,"demo/model.lua",&covered,"ns.all").0,"AB | CD");
    assert_eq!(hover_type(&model,"demo/model.lua",&covered,"ns.narrow").0,"AB");
    assert_eq!(named(&first,"demo","all"),named(&model.rebuild(),"demo","all"));
    let complete=source.replace("'A','B','C','D','N','Good'","'Input','A','B','C','D','N','Good','nullable','narrow','all'").replace("return true","local input=ns.Input\nlocal value=input.nullable\nreturn true");
    assert_eq!(model.save("demo/model.lua",&complete)["errors"],json!([]));
    assert_eq!(hover_type(&model,"demo/model.lua",&complete,"ns.nullable").0,"Good | N");
    let line=complete.lines().position(|line|line.contains("local value=")).unwrap();
    let reply=model.rpc("textDocument/completion",json!({"textDocument":{"uri":typeql_lsp::platform::file_uri(&model.0.join("demo/model.lua"))},"position":{"line":line,"character":"local value=input.".len()}}));
    assert_eq!(reply["items"].as_array().unwrap().iter().find(|item|item["label"]=="nullable").unwrap()["detail"],"Good | N · full · demo.nullable");
}
#[test]
fn saved_type_aliases_use_executed_include_and_map_views() {
    let source="local tq=require('typeql')\nlocal base=tq.namespace('base');base.Text=tq.String;base.Hidden=tq.Number\nlocal all=tq.namespace('all');all:include(tq.ns('base'):hide{'Hidden'}:rename{Text='Word'}:prefix('p_'):suffix('_s'))\ntq.use('all',{map=function(name) local f=assert(io.open('maps','ab'));f:write('x');f:close();return name:upper() end})\nlocal ns=tq.namespace('demo');ns.Input=tq.dimension(tq.Number);ns.field=tq.metric(ns.Input,tq.String);ns.hidden=tq.metric(ns.Input,tq.Number)\nreturn true\n";
    let model=Model::new(&[("demo/model.lua",source)]);assert_eq!(model.rebuild()["errors"],json!([]));let maps=fs::read(model.0.join("maps")).unwrap();assert!(!maps.is_empty());
    for _ in 0..3 {assert_eq!(hover_type(&model,"demo/model.lua",source,"ns.field").0,"P_WORD_S");assert_eq!(hover_type(&model,"demo/model.lua",source,"ns.hidden").0,"Number");}
    assert_eq!(fs::read(model.0.join("maps")).unwrap(),maps,"reader requests do not execute map callbacks");
    let unchanged=model.rebuild();assert_eq!(unchanged["attempt"]["modules_executed"],0);assert_eq!(unchanged["attempt"]["new_cells"],0);
}

fn editor_at(model:&Model,method:&str,path:&str,source:&str,needle:&str)->Value {
    let offset=source.find(needle).unwrap()+needle.len();let prefix=&source[..offset];
    model.rpc(method,json!({"textDocument":{"uri":typeql_lsp::platform::file_uri(&model.0.join(path))},"position":{"line":prefix.matches('\n').count(),"character":prefix.rsplit('\n').next().unwrap().len()}}))
}
#[test]
fn selected_binding_provenance_uses_saved_import_alias_and_current_name_metadata() {
    let provider="local tq=require('typeql')\nlocal ns=tq.namespace('metrics')\nns.Input=tq.dimension(tq.Number)\nns.score=tq.metric(ns.Input,tq.String)\n-- A distinct exported name for the same Cell.\nns.alias_score=ns.score\nns.secret=tq.metric(ns.Input,tq.Number)\nlocal bridge=tq.namespace('bridge');bridge:include(tq.ns('metrics'):only{'alias_score','secret'}:suffix('_included'))\nlocal all=tq.namespace('all');all:include(tq.ns('metrics'):only{'alias_score','secret'}:suffix('_included'));all:include(tq.ns('bridge'))\nreturn true\n";
    let source="local tq=require('typeql')\nlocal f=assert(io.open('calls','ab'));f:write('x');f:close()\ntq.use('all',{only={'alias_score_included','secret_included'},hide={'secret_included'},rename={alias_score_included='points'},prefix='p_',suffix='_s',map=function(name) local f=assert(io.open('maps','ab'));f:write('x');f:close();return name:upper() end})\nlocal input=tq.import('metrics','Input')\nlocal ns=tq.namespace('private');ns.unimported=tq.metric(input,tq.Number)\nlocal value=input.P_POINTS_S\nreturn true\n";
    let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.consumer');return true"),("demo/provider.lua",provider),("demo/consumer.lua",source)]);
    let first=model.rebuild();assert_eq!(first["errors"],json!([]));assert_eq!(named(&first,"metrics","score"),named(&first,"metrics","alias_score"));
    let definition=|line|json!({"uri":typeql_lsp::platform::file_uri(&model.0.join("demo/provider.lua")),"range":{"start":{"line":line,"character":0},"end":{"line":line,"character":0}}});
    let verify=|source:&str,name:&str,line:usize| {
        let provider_uri=typeql_lsp::platform::file_uri(&model.0.join("demo/provider.lua"));let consumer_path=model.0.join("demo/consumer.lua");let consumer=consumer_path.to_str().unwrap();let consumer_uri=typeql_lsp::platform::file_uri(&consumer_path);
        let expected=format!("\n\n**Binding:** [`metrics.alias_score → {name}`]({provider_uri}#L{})\n\n**Imported in:** [`{consumer}`]({consumer_uri}#L1)",line+1);
        let needle=format!("input.{name}");let (_,hover)=hover_type(&model,"demo/consumer.lua",source,&needle);
        let sdk=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();let builtin_uri=typeql_lsp::platform::file_uri(&sdk.join("lua/typeql/dimensions/builtins.lua"));
        let string=format!("[`String`]({builtin_uri}#L4)");
        let header=format!("**metric:** {string}\n\n**Domain:** [`Input`]({provider_uri}#L{}) → {string}\n\nDeclared at [`{name}`]({provider_uri}#L{}){expected}\n\n",line-2,line+1);
        assert_eq!(hover.split("**Functions**").next().unwrap(),header);
        assert_eq!(editor_at(&model,"textDocument/definition","demo/consumer.lua",source,&needle),definition(line));
        let reply=editor_at(&model,"textDocument/completion","demo/consumer.lua",source,"local value=input.");let items=reply["items"].as_array().unwrap();
        let item=items.iter().find(|item|item["label"]==name).unwrap();assert_eq!(item["detail"],format!("String · full · metrics.alias_score → {name}"));assert!(item["documentation"]["value"].as_str().unwrap().contains(&expected));
        for hidden in ["score","alias_score","secret","secret_included","SECRET_INCLUDED","unimported"] {assert!(!items.iter().any(|item|item["label"]==hidden),"{reply}");}
    };
    let maps=fs::read(model.0.join("maps")).unwrap();verify(source,"P_POINTS_S",5);verify(source,"P_POINTS_S",5);assert_eq!(fs::read(model.0.join("maps")).unwrap(),maps,"requests must not execute saved map");
    let renamed=source.replace("prefix='p_'","prefix='q_'").replace("input.P_POINTS_S","input.Q_POINTS_S");assert_eq!(model.save("demo/consumer.lua",&renamed)["errors"],json!([]));verify(&renamed,"Q_POINTS_S",5);
    let shifted=format!("\n{provider}");let changed=model.save("demo/provider.lua",&shifted);assert_eq!(changed["errors"],json!([]));verify(&renamed,"Q_POINTS_S",6);
    assert_eq!(fs::read(model.0.join("calls")).unwrap(),b"xx","provider metadata edits must not replay importing consumer Lua");
    let maps=fs::read(model.0.join("maps")).unwrap();verify(&renamed,"Q_POINTS_S",6);assert_eq!(fs::read(model.0.join("maps")).unwrap(),maps);
    let unchanged=model.rebuild();assert_eq!(unchanged["attempt"]["modules_executed"],0);assert_eq!(unchanged["attempt"]["new_cells"],0);
}

#[path="support/aggregates.rs"]
mod aggregates;
#[path="support/dates.rs"]
mod dates;

#[path="support/membership.rs"]
mod membership;
#[path="support/application.rs"]
mod application;
#[path="support/projections.rs"]
mod projections;
#[path="support/dimension_products.rs"]
mod dimension_products;

#[path="support/nil.rs"]
mod nil;

#[path="support/case.rs"]
mod case;

#[test]
fn namespace_export_reexecution_replaces_own_candidates_and_updates_saved_consumers() {
    let provider=format!("{BASE}return true");
    let consumer="local tq=require('typeql');tq.use('demo');local Item=tq.import('demo','Item');local out=tq.namespace('out');out.selected=Item.a;return true";
    let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.consumer');return true"),("demo/provider.lua",&provider),("demo/consumer.lua",consumer)]);
    let before=model.rebuild();assert_eq!(before["errors"],json!([]));
    let after=model.save("demo/provider.lua",&provider.replace("tq.metric(Item,tq.Number)","tq.metric(Item,tq.String)"));
    assert_eq!(after["errors"],json!([]));
    assert!(!after["attempt"]["modules"].as_array().unwrap().contains(&json!("demo.consumer")),"saved consumer must update without executing its Lua");
    assert_ne!(named(&before,"demo","a"),named(&after,"demo","a"));
    assert_ne!(named(&before,"out","selected"),named(&after,"out","selected"));
}

#[test]
fn compound_metric_domains_publish_and_rebind_saved_consumers() {
    let provider="local tq=require('typeql');local ns=tq.namespace('raw');ns.Items=tq.dimension(tq.Number);ns.Archive=tq.dimension(tq.Number);ns.Other=tq.dimension(tq.Number);ns.amount=tq.metric(ns.Items|ns.Archive,tq.Number);return true";
    let consumer="local tq=require('typeql');tq.use('raw');local Items=tq.import('raw','Items');local Archive=tq.import('raw','Archive');local Other=tq.import('raw','Other');local out=tq.namespace('out');out.items=Items.amount*2;out.archive=Archive.amount*2;out.wide=(Items|Archive|Other).amount;return true";
    let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.consumer');return true"),("demo/provider.lua",provider),("demo/consumer.lua",consumer)]);
    let initial=model.rebuild();assert_eq!(initial["errors"],json!([]));
    named(&initial,"raw","amount");named(&initial,"out","items");named(&initial,"out","archive");
    let widest=model.rpc("typeql/inspect",json!({"cell":named(&initial,"out","wide")}));
    assert_eq!(widest["result"]["value"]["Metric"]["properties"]["nullable"],true);
    let changed=model.save("demo/provider.lua",&provider.replace("tq.Number);return true","tq.String);return true"));
    assert!(changed["errors"].to_string().contains("incompatible"),"{}",changed["errors"]);
    let repaired=model.save("demo/provider.lua",provider);assert_eq!(repaired["errors"],json!([]));
    assert_eq!(named(&initial,"raw","amount"),named(&repaired,"raw","amount"));
    assert_eq!(named(&initial,"out","items"),named(&repaired,"out","items"));
    let narrowed=model.save("demo/provider.lua",&provider.replace("ns.Items|ns.Archive","ns.Items"));
    assert!(narrowed["errors"].to_string().contains("amount"),"{}",narrowed["errors"]);
    let restored=model.save("demo/provider.lua",provider);assert_eq!(restored["errors"],json!([]));
    assert_eq!(named(&initial,"out","archive"),named(&restored,"out","archive"));
    let rejected=model.save("demo/provider.lua",&provider.replace("tq.Number);return true","tq.Number|nil,{inverse=true});return true"));
    assert!(rejected["errors"].to_string().contains("invertible metric cannot return null"),"{rejected}");
    assert!(rejected["names"].as_array().unwrap().iter().any(|row|row[0]=="@error/demo.provider"),"declaration rejection must have an owning module");
    let final_report=model.save("demo/provider.lua",provider);assert_eq!(final_report["errors"],json!([]));
    assert_eq!(named(&initial,"out","archive"),named(&final_report,"out","archive"));
    for report in [&changed,&repaired,&narrowed,&restored,&rejected,&final_report] {
        assert!(!report["attempt"]["modules"].as_array().unwrap().contains(&json!("demo.consumer")),"consumer Lua must not run: {report}");
    }
}

#[test]
fn direct_namespace_aliases_follow_saved_rebinding_without_consumer_lua() {
    let provider="local tq=require('typeql');local ns=tq.namespace('raw');ns.Item=tq.dimension(tq.Number);tq.use('raw');ns.base=tq.metric(ns.Item,tq.Number);local x=ns.Item.base+1;ns.a=x;ns.independent=x;return true";
    let consumer="local tq=require('typeql');local f=assert(io.open('calls','ab'));f:write('x');f:close();local raw=tq.namespace('raw');local out=tq.namespace('out');local a=raw.a;out.b=a;out.c=out.b;out.derived=a+0;out.independent=raw.independent;tq.use('out',{only={'c'},rename={c='chosen'},prefix='p_'});out.result=raw.Item.p_chosen+1;return true";
    let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.consumer');return true"),("demo/provider.lua",provider),("demo/consumer.lua",consumer)]);
    let first=model.rebuild();assert_eq!(first["errors"],json!([]));
    let a=named(&first,"raw","a");assert_eq!(a,named(&first,"out","b"));assert_eq!(a,named(&first,"out","c"));assert_eq!(a,named(&first,"out","independent"));assert_ne!(a,named(&first,"out","derived"));
    for body in ["+2","+3"] {
        let after=model.save("demo/provider.lua",&provider.replace("ns.a=x",&format!("ns.a=ns.Item.base{body}")));assert_eq!(after["errors"],json!([]));
        let next=named(&after,"raw","a");assert_ne!(next,a);assert_eq!(next,named(&after,"out","b"));assert_eq!(next,named(&after,"out","c"));assert_eq!(a,named(&after,"out","independent"));assert_ne!(named(&after,"out","derived"),named(&first,"out","derived"));assert_ne!(named(&after,"out","result"),named(&first,"out","result"));
        let derived=model.rpc("typeql/inspect",json!({"cell":named(&after,"out","derived")}));
        let read=derived["formula"]["inputs"].as_array().unwrap().iter().find_map(|input|input["Cell"].as_str()).unwrap();
        let read=model.rpc("typeql/inspect",json!({"cell":read}));assert_eq!(read["formula"]["operation"],"lookup-read");assert!(read["formula"]["inputs"].as_array().unwrap().iter().any(|input|input["Cell"]==next),"{read}");
        assert!(!after["attempt"]["modules"].as_array().unwrap().contains(&json!("demo.consumer")),"{after}");
    }
    let converged=model.save("demo/provider.lua",provider);assert_eq!(converged["errors"],json!([]));assert_eq!(named(&converged,"raw","a"),named(&converged,"raw","independent"));
    let rewired=consumer.replace("local a=raw.a","local a=raw.independent");
    let same=model.save("demo/consumer.lua",&rewired);assert_eq!(same["errors"],json!([]));assert_eq!(named(&same,"out","b"),a);let binding=same["names"].as_array().unwrap().iter().find(|row|row[0]=="out"&&row[1]=="b").unwrap();assert_eq!(binding[2]["source"],json!({"namespace":"raw","name":"independent"}));
    let unrelated=model.save("demo/provider.lua",&provider.replace("ns.a=x","ns.a=ns.Item.base+4"));assert_eq!(unrelated["errors"],json!([]));assert_eq!(named(&unrelated,"out","b"),a);
    let selected=model.save("demo/provider.lua",&provider.replace("ns.independent=x","ns.independent=ns.Item.base+5"));assert_eq!(selected["errors"],json!([]));assert_eq!(named(&selected,"out","b"),named(&selected,"raw","independent"));assert_eq!(named(&selected,"out","c"),named(&selected,"raw","independent"));
    assert_eq!(fs::read(model.0.join("calls")).unwrap(),b"xx");
}

#[test]
fn direct_alias_deletion_error_and_cycle_repair_preserve_independent_cells_and_metadata() {
    let provider="local tq=require('typeql');local ns=tq.namespace('raw');ns.Item=tq.dimension(tq.Number);tq.use('raw');ns.base=tq.metric(ns.Item,tq.Number);local x=ns.Item.base+1;ns.a=x;ns.independent=x;return true";
    let consumer="local tq=require('typeql')
local f=assert(io.open('calls','ab'));f:write('x');f:close()
local raw=tq.namespace('raw');local out=tq.namespace('out')
--- Alias B documentation.
out.b=raw.a
--- Alias C documentation.
out.c=out.b
out.independent=raw.independent
out.derived=raw.a+0
tq.use('out',{only={'c'}})
out.applied=raw.Item.c
return true";
    let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.consumer');return true"),("demo/provider.lua",provider),("demo/consumer.lua",consumer)]);
    let first=model.rebuild();assert_eq!(first["errors"],json!([]));let original=named(&first,"raw","a");
    for body in ["", "ns.a=ns.Item.base+'bad'", "ns.a=tq.namespace('out').b", "ns.a=ns.a"] {
        let broken=model.save("demo/provider.lua",&provider.replace("ns.a=x",body));assert!(!broken["errors"].as_array().unwrap().is_empty(),"{broken}");
        let b=model.rpc("typeql/inspect",json!({"cell":named(&broken,"out","b")}));let applied=model.rpc("typeql/inspect",json!({"cell":named(&broken,"out","applied")}));assert_eq!(applied["result"]["value"]["Error"],b["result"]["value"]["Error"],"dependent must retain the original cause: {applied}");
        if !body.contains("out") && body!="ns.a=ns.a" {assert_eq!(named(&broken,"out","b"),named(&broken,"out","c"));}assert_eq!(named(&broken,"out","independent"),original);
        if body.contains("out") || body=="ns.a=ns.a" {assert!(broken["errors"].to_string().contains("cyclic metric names"),"{broken}");}
        let repaired=model.save("demo/provider.lua",provider);assert_eq!(repaired["errors"],json!([]));assert_eq!(named(&repaired,"out","b"),original);assert_eq!(named(&repaired,"out","c"),original);
        for name in ["b","c"] {let row=repaired["names"].as_array().unwrap().iter().find(|row|row[0]=="out"&&row[1]==name).unwrap();assert_eq!(row[2]["metadata"]["doc"],format!("Alias {} documentation.",name.to_uppercase()));assert!(row[2]["metadata"]["definition"]["path"].as_str().unwrap().ends_with("demo/consumer.lua"));}
    }
    assert_eq!(fs::read(model.0.join("calls")).unwrap(),b"x");
}

#[test]
fn memo_returned_actual_namespace_reference_keeps_its_source_after_replay() {
    let provider="local tq=require('typeql');local ns=tq.namespace('raw');ns.Item=tq.dimension(tq.Number);ns.base=tq.metric(ns.Item,tq.Number);tq.use('raw');ns.a=ns.Item.base+1;return true";
    let factory="local tq=require('typeql');return function() local f=assert(io.open('imports','ab'));f:write('x');f:close();return tq.namespace('raw').a end";
    let consumer="local tq=require('typeql');local marker=1;tq.namespace('out').alias=require('demo.reference')();return true";
    let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.consumer');return true"),("demo/provider.lua",provider),("demo/reference.lua",factory),("demo/consumer.lua",consumer)]);
    let first=model.rebuild();assert_eq!(first["errors"],json!([]));assert_eq!(named(&first,"raw","a"),named(&first,"out","alias"));
    let second=model.save("demo/provider.lua",&provider.replace("+1","+2"));assert_eq!(second["errors"],json!([]));assert_eq!(named(&second,"raw","a"),named(&second,"out","alias"));
    let replay=model.save("demo/consumer.lua",&consumer.replace("marker=1","marker=2"));assert_eq!(replay["errors"],json!([]));assert_eq!(fs::read(model.0.join("imports")).unwrap(),b"x");
    let third=model.save("demo/provider.lua",&provider.replace("+1","+3"));assert_eq!(third["errors"],json!([]));assert_eq!(named(&third,"raw","a"),named(&third,"out","alias"));assert_eq!(fs::read(model.0.join("imports")).unwrap(),b"x");
    let missing=model.save("demo/provider.lua",&provider.replace("ns.a=ns.Item.base+1;",""));assert!(missing["errors"].to_string().contains("no namespace export raw.a"));assert!(missing["names"].as_array().unwrap().iter().any(|row|row[0].as_str().is_some_and(|ns|ns.starts_with("@error/")) && row[2]["metadata"]["scope"]=="out" && row[2]["metadata"]["name"]=="alias"));
}

#[test]
fn failed_module_before_late_use_keeps_its_cause_after_owner_reopen() {
    let valid=format!("require('demo.independent');local f=assert(io.open('attempts','a'));f:write('x');f:close();{BASE}ns.total=Item.a+1;tq.use('demo');return true");
    let model=Model::new(&[("demo/model.lua",&valid),("demo/independent.lua",
        "local tq=require('typeql');local ns=tq.namespace('healthy');ns.Item=tq.dimension(tq.String);return true")]);
    assert_eq!(model.rebuild()["errors"],json!([]));
    let broken=valid.replace("tq.use('demo')","error('before late import');tq.use('demo')");
    let report=model.save("demo/model.lua",&broken);
    assert!(report["errors"].to_string().contains("before late import"),"{report}");
    assert_eq!(fs::read(model.0.join("attempts")).unwrap().len(),2);
    let stopped=model.command(&["owner","stop"]);
    assert!(stopped.status.success(),"{}",String::from_utf8_lossy(&stopped.stderr));
    let cold=model.rebuild();
    assert!(cold["errors"].to_string().contains("before late import"),"{cold}");
    assert_eq!(cold["revision"],report["revision"],"{cold}");
    assert_eq!(fs::read(model.0.join("attempts")).unwrap().len(),2,"cold read replayed failed Lua");
    named(&cold,"healthy","Item");
    fs::write(model.0.join("demo/model.lua"),&valid).unwrap();
    let repaired=model.rebuild();
    assert_eq!(repaired["errors"],json!([]));
    assert_eq!(fs::read(model.0.join("attempts")).unwrap().len(),3,"repair must execute once");
    named(&repaired,"healthy","Item");
}

#[test]
fn d1_assignment_exports_and_unassigned_declarations_stay_local() {
    let provider="local tq=require('typeql');local ns=tq.namespace('core');ns.User=tq.dimension(tq.Number);ns.name=tq.metric(ns.User,tq.String);local hidden=tq.metric(ns.User,tq.Number);tq.use('core');local computed=ns.User.name;return true";
    let consumer="local tq=require('typeql');tq.use('core');local User=tq.import('core','User');local out=tq.namespace('out');out.visible=User.name;out.missing=User.hidden;return true";
    let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.consumer');return true"),("demo/provider.lua",provider),("demo/consumer.lua",consumer)]);
    let report=model.rebuild();named(&report,"core","User");named(&report,"core","name");named(&report,"out","visible");
    assert!(!report["names"].as_array().unwrap().iter().any(|row|row[0]=="core"&&matches!(row[1].as_str(),Some("hidden"|"computed"))));
    let errors=report["errors"].as_array().unwrap();assert!(!errors.is_empty());
    assert!(errors.iter().all(|e|e["message"].as_str().unwrap().contains("no metric hidden")&&e.to_string().contains("consumer.lua")),"{errors:?}");
}

#[test]
fn d2_namespaces_span_files_and_files_span_namespaces() {
    let a="local tq=require('typeql');local core=tq.namespace('core');core.User=tq.dimension(tq.Number);core.name=tq.metric(core.User,tq.String);return true";
    let b="local tq=require('typeql');local User=tq.import('core','User');local core=tq.namespace('core');local finance=tq.namespace('finance');core.email=tq.metric(User,tq.String);finance.ltv=tq.metric(User,tq.Number);return true";
    let report=Model::new(&[("demo/model.lua","require('demo.a');require('demo.b');return true"),("demo/a.lua",a),("demo/b.lua",b)]).rebuild();assert_eq!(report["errors"],json!([]));
    for name in ["User","name","email"] {named(&report,"core",name);}named(&report,"finance","ltv");
    assert!(!report["names"].as_array().unwrap().iter().any(|row|row[0]=="finance"&&row[1]=="email"));
}

#[test]
fn d3_import_views_chains_and_explicit_reexport_without_transitivity() {
    let provider="local tq=require('typeql');local core=tq.namespace('core');core.User=tq.dimension(tq.Number);local fin=tq.namespace('finance');fin.ltv=tq.metric(core.User,tq.Number);fin.arpu=tq.metric(core.User,tq.Number);fin.debug_score=tq.metric(core.User,tq.Number);return true";
    for (view,visible,hidden) in [
        ("tq.use('finance',{only={'ltv'}})","ltv","arpu"),
        ("tq.use('finance',{hide={'debug_score'}})","arpu","debug_score"),
        ("tq.use('finance',{rename={ltv='lifetime_value'}})","lifetime_value","ltv"),
        ("tq.use('finance',{prefix='fin_'})","fin_ltv","ltv"),
        ("tq.use('finance',{suffix='_fin'})","ltv_fin","ltv"),
        ("tq.use('finance',{map=function(n) return n:upper() end})","LTV","ltv"),
        ("tq.use(tq.ns('finance'):only{'ltv','arpu'}:suffix('_x'))","arpu_x","arpu"),
    ] {
        let source=format!("local tq=require('typeql');require('demo.provider');{view};local User=tq.import('core','User');local out=tq.namespace('out');out.visible=User.{visible};out.hidden=User.{hidden};return true");
        let model=Model::new(&[("demo/model.lua",&source),("demo/provider.lua",provider)]);let report=model.rebuild();
        let actual=model.rpc("typeql/inspect",json!({"cell":named(&report,"out","visible")}));assert!(actual["result"]["value"]["Error"].is_null(),"{actual}");
        assert!(report["errors"].to_string().contains(&format!("no metric {hidden}")),"{report}");
    }
    let bridge="local tq=require('typeql');tq.use('finance');local bridge=tq.namespace('bridge');bridge:include(tq.ns('finance'):only{'ltv'}:suffix('_fin'));local all=tq.namespace('all');all:include(tq.ns('bridge'));return true";
    let source="local tq=require('typeql');require('demo.provider');require('demo.bridge');tq.use('all');local User=tq.import('core','User');local out=tq.namespace('out');out.visible=User.ltv_fin;out.hidden=User.arpu;return true";
    let model=Model::new(&[("demo/model.lua",source),("demo/provider.lua",provider),("demo/bridge.lua",bridge)]);let report=model.rebuild();
    assert!(report["errors"].to_string().contains("no metric arpu"),"{report}");
    let actual=model.rpc("typeql/inspect",json!({"cell":named(&report,"out","visible")}));assert!(actual["result"]["value"]["Error"].is_null(),"{actual}");
    assert!(!report["names"].as_array().unwrap().iter().any(|row|matches!(row[0].as_str(),Some("bridge"|"all"))&&row[1]=="ltv_fin"),"include stores views rather than copied candidates");
    let collision=source.replace("tq.use('all')","tq.use('all');tq.use('finance',{rename={arpu='ltv_fin'},only={'arpu'}})");
    let collided=Model::new(&[("demo/model.lua",&collision),("demo/provider.lua",provider),("demo/bridge.lua",bridge)]).rebuild();
    assert!(collided["errors"].as_array().unwrap().iter().any(|e|e["message"].as_str().is_some_and(|m|m.contains("ambiguous metric ltv_fin"))&&e["related"].as_array().is_some_and(|p|p.len()>=2)),"{}",collided["errors"]);
    let repaired=collision.replace("arpu='ltv_fin'","arpu='separate_arpu'");
    let report=Model::new(&[("demo/model.lua",&repaired),("demo/provider.lua",provider),("demo/bridge.lua",bridge)]).rebuild();assert!(!report["errors"].to_string().contains("ambiguous"),"{}",report["errors"]);
}

#[test]
fn d6_a_new_metric_in_an_imported_namespace_reselects_without_running_consumers() {
    let base="local tq=require('typeql');local core=tq.namespace('core');core.User=tq.dimension(tq.Number);core.stable=tq.metric(core.User,tq.Number);return true";
    let empty="local tq=require('typeql');local extra=tq.namespace('extra');return true";
    let present="local tq=require('typeql');local extra=tq.namespace('extra');extra.vim=tq.metric(tq.import('core','User'),tq.Number);return true";
    let consumer="local tq=require('typeql');local f=assert(io.open('calls','ab'));f:write('x');f:close();tq.use('extra');tq.use('core');local User=tq.import('core','User');local out=tq.namespace('out');out.selected=User.vim;out.stable=User.stable;return true";
    let model=Model::new(&[("demo/model.lua","require('demo.base');require('demo.extra');require('demo.consumer');return true"),("demo/base.lua",base),("demo/extra.lua",empty),("demo/consumer.lua",consumer)]);
    let missing=model.rebuild();assert!(missing["errors"].to_string().contains("no metric vim"),"{missing}");
    let added=model.save("demo/extra.lua",present);assert_eq!(added["errors"],json!([]));
    let selected=named(&added,"out","selected");let vim=named(&added,"extra","vim");assert_ne!(named(&missing,"out","selected"),selected);
    let read=model.rpc("typeql/inspect",json!({"cell":&selected}));assert!(read["formula"]["inputs"].as_array().unwrap().iter().any(|input|input["Cell"]==vim),"{read}");
    let removed=model.save("demo/extra.lua",empty);assert!(removed["errors"].to_string().contains("no metric vim"),"{removed}");assert_eq!(named(&missing,"out","selected"),named(&removed,"out","selected"));
    let repaired=model.save("demo/extra.lua",present);assert_eq!(repaired["errors"],json!([]));assert_eq!(named(&repaired,"out","selected"),selected);assert_eq!(named(&repaired,"extra","vim"),vim);
    let failed=model.save("demo/extra.lua","error('provider broken')");assert!(failed["errors"].to_string().contains("provider broken"),"{failed}");assert_ne!(named(&failed,"out","selected"),selected);
    let final_report=model.save("demo/extra.lua",present);assert_eq!(final_report["errors"],json!([]));assert_eq!(named(&final_report,"out","selected"),selected);
    for (report,modules) in [(&added,vec!["demo.extra","demo.model"]),(&removed,vec!["demo.extra","demo.model"]),(&repaired,vec!["demo.extra","demo.model"]),(&failed,vec!["demo.extra"]),(&final_report,vec!["demo.extra","demo.model"])] {
        assert_eq!(report["attempt"]["modules_executed"],modules.len(),"{}",report["attempt"]);assert_eq!(report["attempt"]["modules"],json!(modules),"{}",report["attempt"]);
        assert_eq!(named(report,"core","stable"),named(&missing,"core","stable"));assert_eq!(named(report,"out","stable"),named(&missing,"out","stable"));
    }
    assert_eq!(fs::read(model.0.join("calls")).unwrap(),b"x");
}

#[test]
fn namespace_include_refreshes_saved_reads_after_exports_and_dependencies_change() {
    let provider="local tq=require('typeql');local core=tq.namespace('core');core.Row=tq.dimension(tq.Number);local first=tq.namespace('first');local second=tq.namespace('second');first.one=tq.metric(core.Row,tq.Number);second.two=tq.metric(core.Row,tq.Number);return true";
    let bridge="local tq=require('typeql');local report=tq.namespace('report');report:include(tq.ns('first'));return true";
    let consumer="local tq=require('typeql');local f=assert(io.open('calls','ab'));f:write('x');f:close();tq.use('report');local Row=tq.import('core','Row');local out=tq.namespace('out');out.one=Row.one;out.two=Row.two;out.three=Row.three;return true";
    let model=Model::new(&[("demo/model.lua","require('demo.provider');require('demo.bridge');require('demo.consumer');return true"),("demo/provider.lua",provider),("demo/bridge.lua",bridge),("demo/consumer.lua",consumer)]);
    let first=model.rebuild();assert!(first["errors"].to_string().contains("no metric two"));
    let expanded=model.save("demo/provider.lua",&provider.replace("return true","first.two=second.two;return true"));assert!(!expanded["errors"].to_string().contains("no metric two"),"{expanded}");assert_ne!(named(&first,"out","two"),named(&expanded,"out","two"));
    let switched=model.save("demo/bridge.lua",&bridge.replace("'first'","'second'"));assert!(switched["errors"].to_string().contains("no metric one"),"{switched}");assert_ne!(named(&expanded,"out","two"),named(&switched,"out","two"));
    let selected=model.rpc("typeql/inspect",json!({"cell":named(&switched,"out","two")}));assert!(selected["formula"]["inputs"].as_array().unwrap().iter().any(|i|i["Cell"]==named(&switched,"second","two")),"{selected}");
    let grown=model.save("demo/provider.lua",&provider.replace("return true","second.three=second.two+3;return true"));assert!(!grown["errors"].to_string().contains("no metric three"),"{grown}");assert_ne!(named(&switched,"out","three"),named(&grown,"out","three"));
    let changed=model.save("demo/provider.lua",&provider.replace("second.two=tq.metric(core.Row,tq.Number)","second.two=tq.metric(core.Row,tq.String)").replace("return true","second.three=second.two;return true"));assert_eq!(named(&changed,"second","two"),named(&changed,"second","three"));assert_ne!(named(&grown,"out","two"),named(&changed,"out","two"));
    for (report,module) in [(&expanded,"demo.provider"),(&switched,"demo.bridge"),(&grown,"demo.provider"),(&changed,"demo.provider")] {assert_eq!(report["attempt"]["modules_executed"],2,"{}",report["attempt"]);assert_eq!(report["attempt"]["modules"],json!([module,"demo.model"]));assert_eq!(named(report,"core","Row"),named(&first,"core","Row"));}
    assert_eq!(fs::read(model.0.join("calls")).unwrap(),b"x");
}
