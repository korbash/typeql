use serde_json::json;
use std::{fs, path::Path, process::Command};
#[test]
fn durable_restart_rebinds_sources_decoded_from_asof_formulas() {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let dir = std::env::temp_dir().join(format!("typeql asof restart {}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("typeql.json"), json!({"library":sdk}).to_string()).unwrap();
    fs::write(dir.join("model.lua"),r#"
local fixture=require('spec.asof_sql_fixtures')()
local queries={}
for _,name in ipairs{'lookup','renamed','aggregate'} do queries[name]=fixture.project:compile_sql(fixture.queries[name]) end
print(require('typeql.json').encode(queries))
"#).unwrap();
    fs::write(dir.join("audit.lua"),"local n=require('typeql.native'); print(require('typeql.json').encode(n.request{operation='storage',method='audit'}))").unwrap();
    let run = |script| {
        let out = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
            .args(["--run", script])
            .current_dir(&dir)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_ROOT", &dir)
            .env("TYPEQL_STORE_FILE", dir.join("graph.redb"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let first = run("model.lua");
    let before = run("audit.lua");
    assert_eq!(first, run("model.lua"));
    let after = run("audit.lua");
    assert_eq!(before["valid"], true);
    assert_eq!(after["valid"], true);
    assert_eq!(
        before["objects"], after["objects"],
        "reconstructed sources duplicated formula objects"
    );
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn durable_owner_restart_reuses_definitions_plans_and_callable_bindings() {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let dir = std::env::temp_dir().join(format!("typeql restart {}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("typeql.json"), json!({"library":sdk}).to_string()).unwrap();
    fs::write(dir.join("model.lua"), r#"
local tq=require('typeql')
local N=require('typeql.native')
local D=require('typeql.dimensions.core')
local E=require('typeql.metric')
local p=tq.project{name='restart'}
local Item=p:dimension('Item',tq.Number)
local id=p:metric(Item,'id',tq.Number,{inverse=true})
Item:from(p:table('items',{id=Item.id}))
local captured=3
local query=function() return Item:filter(Item.id:eq(captured)):select{'id'} end
p:export{example={Item=Item,query=query,alias=query}}
D.sync_declarations(p)
local binding=N.request{operation='storage',method='name',scope_id=require('typeql.namespaces').state(p:namespace('example')).id,name='query'}
local alias=N.request{operation='storage',method='name',scope_id=require('typeql.namespaces').state(p:namespace('example')).id,name='alias'}
assert(binding[1].binding.target_id==alias[1].binding.target_id)
print(require('typeql.json').encode{project=require('typeql.project').state(p).native_id,
  dimension=D.sets.state(Item).key,declaration=D.state(id).native_id,
  plan=E.state(D.unwrap(Item)).plan.id,callable=binding[1].binding.target_id,sql=p:compile_sql(p:namespace('example').query())})
"#).unwrap();
    fs::write(dir.join("audit.lua"),"local n=require('typeql.native'); print(require('typeql.json').encode(n.request{operation='storage',method='audit'}))").unwrap();
    let run = |script| {
        let out = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
            .args(["--run", script])
            .current_dir(&dir)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_ROOT", &dir)
            .env("TYPEQL_STORE_FILE", dir.join("graph.redb"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let first = run("model.lua");
    let audit = run("audit.lua");
    assert_eq!(audit["valid"], true);
    assert_eq!(first, run("model.lua"));
    let second = run("audit.lua");
    assert_eq!(second["valid"], true);
    assert_eq!(
        audit["objects"], second["objects"],
        "unchanged replay appended semantic objects"
    );
    let source = fs::read_to_string(dir.join("model.lua")).unwrap();
    fs::write(dir.join("model.lua"), format!("-- changed input\n{source}")).unwrap();
    let changed = run("model.lua");
    assert_ne!(first["project"], changed["project"]);
    assert_eq!(first["sql"], changed["sql"]);
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn run_keeps_the_calling_directory_when_the_project_is_redirected() {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let dir = std::env::temp_dir().join(format!("typeql run {}", uuid::Uuid::new_v4()));
    let project = dir.join("example");
    fs::create_dir_all(&project).unwrap();
    fs::write(dir.join("typeql.json"), r#"{"project":"example"}"#).unwrap();
    fs::write(
        project.join("typeql.json"),
        json!({"library":sdk}).to_string(),
    )
    .unwrap();
    fs::write(dir.join("marker.txt"), "caller").unwrap();
    fs::write(
        dir.join("check.lua"),
        r#"
assert(os.getenv('TYPEQL_ROOT') == arg[1])
local file = assert(io.open('marker.txt'))
assert(file:read('*a') == 'caller')
file:close()
print('caller path and redirected project OK')
"#,
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
        .args(["--run", "check.lua"])
        .arg(typeql_lsp::platform::normalized(
            &project.canonicalize().unwrap(),
        ))
        .current_dir(&dir)
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .env_remove("TYPEQL_ROOT")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("redirected project OK"));
    assert!(!dir.join(".typeql").exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn public_cli_uses_an_unrelated_project() {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let dir = std::env::temp_dir().join(format!("typeql cli {}", uuid::Uuid::new_v4()));
    fs::create_dir_all(dir.join("lua/demo")).unwrap();
    fs::create_dir_all(dir.join("spec")).unwrap();
    fs::write(
        dir.join("typeql.json"),
        json!({"library":sdk,"entrypoint":"demo.model"}).to_string(),
    )
    .unwrap();
    fs::write(dir.join("lua/demo/model.lua"),r#"local tq=require('typeql')
local p=tq.project{name='demo'};local Item=p:dimension('Item',tq.Number);p:metric(Item,'id',tq.Number,{inverse=true});local Items=p:table('items',{id=Item.id});Item:from(Items)
return function() return {project=p,base={Item=Item},tables={Items=Items},dimensions={},queries={names={'items'},items=function() return Item:select{'id'} end}} end"#).unwrap();
    fs::write(
        dir.join("spec/sample_spec.lua"),
        "describe('sample',function() it('works',function() assert(2+2==4) end) end)",
    )
    .unwrap();
    let run = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
            .args(args)
            .current_dir(&dir)
            .env("TYPEQL_ROOT", &dir)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8(o.stdout).unwrap()
    };
    assert!(run(&["doctor"]).contains("demo.model"));
    assert!(run(&["inspect", "base.Item", "--filter", "id=1"]).contains("Filter: id=1"));
    assert!(run(&["sql", "items"]).contains("SELECT"));
    assert!(run(&["schema"]).contains("items"));
    assert!(run(&["test"]).contains("\"tests\":1"));
    let o = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
        .args(["sql", "items", "--shift", "-1"])
        .current_dir(&dir)
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .output()
        .unwrap();
    assert!(!o.status.success());
    fs::remove_dir_all(dir).unwrap();
}
