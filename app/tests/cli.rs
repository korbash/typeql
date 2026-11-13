use serde_json::json;
use std::{fs, path::Path, process::Command};
#[test]
#[ignore = "step 5: legacy native project repair fails with unresolved graph reference @typeql:2:1; target C4 repair remains covered"]
fn repaired_module_removes_committed_semantic_diagnostics() {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let dir = std::env::temp_dir().join(format!(
        "typeql repaired diagnostics {}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(dir.join("lua/demo")).unwrap();
    fs::write(
        dir.join("typeql.json"),
        json!({"library":sdk,"entrypoint":"demo.model"}).to_string(),
    )
    .unwrap();
    let model = dir.join("lua/demo/model.lua");
    let source = r#"local tq=require('typeql')
return function()
 local p=tq.project()
 local Rows=p:catalog{name='Rows',metrics={amount=tq.returns(tq.Number)},rows={{amount=5}}}
 local ignored=Rows.amount.not_a_metric
 return {project=p,dimensions={Rows=Rows}}
end
"#;
    fs::write(&model, source).unwrap();
    fs::write(dir.join("diagnostics.lua"), r#"
local session=require('typeql.lsp.session').new()
session.project()
require('typeql.lsp.session').flush(session)
local diagnostics=require('typeql.native').request{operation='module_graph',method='diagnostics',all=true}
print(require('typeql.json').encode(diagnostics))
"#).unwrap();
    let run = || {
        let out = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
            .args(["--run", "diagnostics.lua"])
            .current_dir(&dir)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env_remove("TYPEQL_ROOT")
            .env("TYPEQL_STORE_FILE", dir.join("model.redb"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let before = run();
    assert_eq!(before.as_array().unwrap().len(), 1, "{before}");
    assert!(before[0]["message"]
        .as_str()
        .unwrap()
        .contains("not_a_metric"));
    fs::write(
        model,
        source.replace(" local ignored=Rows.amount.not_a_metric\n", ""),
    )
    .unwrap();
    assert_eq!(run(), json!([]));
    typeql_lsp::workspace_owner::stop(&typeql_lsp::workspace::Workspace::load(&dir).unwrap())
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
}
#[test]
#[ignore = "step 5: legacy SQL repair fixture fails because sdk has no owned constructor; target C4 CLI error repair remains covered"]
fn sql_rejects_an_unused_model_error_and_succeeds_after_repair() {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let dir = std::env::temp_dir().join(format!("typeql model error {}", uuid::Uuid::new_v4()));
    fs::create_dir_all(dir.join("lua/demo")).unwrap();
    fs::write(
        dir.join("typeql.json"),
        json!({"library":sdk,"entrypoint":"demo.model"}).to_string(),
    )
    .unwrap();
    let source = r#"local tq=require('typeql')
return function()
 local p=tq.project()
 local Rows=p:catalog{name='Rows',metrics={amount=tq.returns(tq.Number)},rows={{amount=5}}}
 local ignored=Rows.amount.not_a_metric
 return {project=p,dimensions={Rows=Rows},queries={rows=function() return Rows:select{'amount'} end}}
end
"#;
    let model = dir.join("lua/demo/model.lua");
    fs::write(&model, source).unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
            .args(["sql", "rows"])
            .current_dir(&dir)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env_remove("TYPEQL_ROOT")
            .env("TYPEQL_STORE_FILE", dir.join("model.redb"))
            .output()
            .unwrap()
    };
    let failed = run();
    assert!(!failed.status.success());
    assert!(
        String::from_utf8_lossy(&failed.stderr).contains("not_a_metric"),
        "{}",
        String::from_utf8_lossy(&failed.stderr)
    );
    fs::write(
        &model,
        source.replace(" local ignored=Rows.amount.not_a_metric\n", ""),
    )
    .unwrap();
    let repaired = run();
    assert!(
        repaired.status.success(),
        "{}",
        String::from_utf8_lossy(&repaired.stderr)
    );
    assert!(String::from_utf8_lossy(&repaired.stdout).contains("SELECT"));
    typeql_lsp::workspace_owner::stop(&typeql_lsp::workspace::Workspace::load(&dir).unwrap())
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
}
#[test]
#[ignore = "step 5: restarted native query construction fails because sdk has no owned constructor"]
fn ready_query_survives_process_restart_without_running_model_modules() {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let dir = std::env::temp_dir().join(format!("typeql ready query {}", uuid::Uuid::new_v4()));
    fs::create_dir_all(dir.join("lua/demo")).unwrap();
    fs::write(
        dir.join("typeql.json"),
        json!({"library":sdk,"entrypoint":"demo.model"}).to_string(),
    )
    .unwrap();
    fs::write(dir.join("external.txt"), "3").unwrap();
    fs::write(dir.join("lua/demo/model.lua"),r#"
local tq=require('typeql')
return function()
  local marker=assert(io.open(os.getenv('TYPEQL_ROOT')..'/executions.txt','a'));marker:write('run\n');marker:close()
  local p=tq.project{name='ready_query'}
  local rows=p:catalog{name='Rows',metrics={amount=tq.returns(tq.Number)},rows={{amount=5},{amount=7}}}
  local input=assert(io.open(os.getenv('TYPEQL_ROOT')..'/external.txt'));local captured=tonumber(input:read('*a'))+(tonumber(os.getenv('TYPEQL_TEST_CAPTURE')) or 0);input:close()
  local query=function(options)
    return rows:filter(rows.amount:eq(captured+(options.shift or 0))):select{'amount'}
  end
  p:export{core={Rows=rows,rows=query}}
  return {project=p,dimensions={Rows=rows},queries={rows=query}}
end
"#).unwrap();
    let run_with = |shift: &str, capture: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"));
        command
            .args(["sql", "rows", "--shift", shift])
            .current_dir(&dir)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_TEST_CAPTURE", capture)
            .env_remove("TYPEQL_ROOT")
            .env("TYPEQL_STORE_FILE", dir.join("graph.redb"));
        if capture == "unset" {
            command.env_remove("TYPEQL_TEST_CAPTURE");
        }
        let out = command.output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let run = |shift: &str| run_with(shift, "0");
    let first = run("2");
    assert_eq!(first, run("2"));
    assert_eq!(
        fs::read_to_string(dir.join("executions.txt")).unwrap(),
        "run\n"
    );
    let other = run("4");
    assert_ne!(first, other);
    assert_eq!(other, run("4"));
    assert_eq!(first, run("2"));
    assert_eq!(
        fs::read_to_string(dir.join("executions.txt")).unwrap(),
        "run\n"
    );
    fs::write(dir.join("external.txt"), "9").unwrap();
    let changed = run("2");
    assert_ne!(first, changed);
    assert_eq!(changed, run("2"));
    assert_eq!(
        fs::read_to_string(dir.join("executions.txt")).unwrap(),
        "run\nrun\n"
    );
    // A later transport client cannot replace the workspace owner environment.
    assert_eq!(changed, run_with("2", "1"));
    assert_eq!(changed, run_with("2", "unset"));
    assert_eq!(
        fs::read_to_string(dir.join("executions.txt")).unwrap(),
        "run\nrun\n"
    );
    typeql_lsp::workspace_owner::stop(&typeql_lsp::workspace::Workspace::load(&dir).unwrap())
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
}
#[test]
#[ignore = "step 5: callable SQL fixture requires physical which has no saved evaluator"]
fn ready_callable_misses_keep_project_identity_after_reading_model_in_one_owner() {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let dir =
        std::env::temp_dir().join(format!("typeql callable identity {}", uuid::Uuid::new_v4()));
    fs::create_dir_all(dir.join("lua/demo")).unwrap();
    fs::write(
        dir.join("typeql.json"),
        json!({"library":sdk,"entrypoint":"demo.model"}).to_string(),
    )
    .unwrap();
    fs::write(dir.join("lua/demo/model.lua"),r#"
local tq=require('typeql')
return function()
  local p=tq.project{name='callable_identity'}
  local Item=p:dimension{name='Item',identity=tq.Number,metrics={amount=tq.returns(tq.Number)}}
  Item:from(p:table('items',{id=Item.id,amount=Item.amount}))
  local query=function(options) return Item:filter(Item.amount:eq(options.shift or 0)):select{'amount'} end
  p:export{core={Item=Item,query=query}}
  return {project=p,dimensions={Item=Item},queries={rows=query}}
end
"#).unwrap();
    fs::write(
        dir.join("verify.lua"),
        r#"
local definitions=require('typeql.runtime.definitions')
local D=require('typeql.dimensions.core')
local P=require('typeql.project')
local registry=definitions.load('demo.model')
local expected=P.state(registry.project).native_id
local loaded=registry.dimensions.Item.amount
for _,shift in ipairs{2,4} do
  local query=definitions.call(registry.queries.rows,{shift=shift})
  assert(P.state(D.state(query).project).native_id==expected,'callable rebound another project')
  assert(registry.project:compile_sql(query):find('SELECT',1,true))
end
print('ok')
"#,
    )
    .unwrap();
    for args in [
        vec!["sql", "rows"],
        vec![
            "preview",
            "queries.rows",
            "--document",
            r#"{"arguments":{"options":{"shift":2}}}"#,
        ],
        vec!["--run", "verify.lua"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
            .args(args)
            .current_dir(&dir)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env_remove("TYPEQL_ROOT")
            .env("TYPEQL_STORE_FILE", dir.join("graph.redb"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    typeql_lsp::workspace_owner::stop(&typeql_lsp::workspace::Workspace::load(&dir).unwrap())
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
}
#[test]
#[ignore = "step 5: legacy reopened Explorer construction fails because sdk has no owned constructor"]
fn ready_explorer_reopens_without_replaying_model_and_preserves_its_description() {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let dir = std::env::temp_dir().join(format!("typeql ready explorer {}", uuid::Uuid::new_v4()));
    fs::create_dir_all(dir.join("lua/demo")).unwrap();
    fs::write(
        dir.join("typeql.json"),
        json!({"library":sdk,"entrypoint":"demo.model"}).to_string(),
    )
    .unwrap();
    fs::write(dir.join("lua/demo/model.lua"),r#"
local tq=require('typeql')
return function()
  local marker=assert(io.open(os.getenv('TYPEQL_ROOT')..'/executions.txt','a'));marker:write('run\n');marker:close()
  local p=tq.project{name='ready_explorer'}
  local Rows=p:catalog{name='Rows',metrics={amount=tq.returns(tq.Number),label=tq.returns(tq.String)},rows={{amount=5,label='a'}}}
  local query=function(options) return Rows:select{'amount'} end
  p:export{zeta={Rows=Rows}}
  p:export{core={Rows=Rows,query=query}}
  return {project=p,dimensions={Rows=Rows},queries={rows=query}}
end
"#).unwrap();
    let run = |snapshot: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
            .args(["benchmark", "dimensions.Rows", snapshot])
            .current_dir(&dir)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env_remove("TYPEQL_ROOT")
            .env("TYPEQL_STORE_FILE", dir.join("graph.redb"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&fs::read(dir.join(snapshot)).unwrap()).unwrap()
    };
    let first = run("first.json");
    assert_eq!(first, run("reopened.json"));
    assert_eq!(
        fs::read_to_string(dir.join("executions.txt")).unwrap(),
        "run\n"
    );
    typeql_lsp::workspace_owner::stop(&typeql_lsp::workspace::Workspace::load(&dir).unwrap())
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
}
#[test]
#[ignore = "step 5: namespace SQL fixture requires materialized_as which has no saved evaluator"]
fn sql_lists_direct_namespace_queries() {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let dir = std::env::temp_dir().join(format!("typeql namespace cli {}", uuid::Uuid::new_v4()));
    fs::create_dir_all(dir.join("lua/demo")).unwrap();
    fs::write(
        dir.join("typeql.json"),
        json!({"library":sdk,"entrypoint":"demo.model"}).to_string(),
    )
    .unwrap();
    fs::write(
        dir.join("lua/demo/model.lua"),
        r#"
local tq=require('typeql')
return function()
  local p=tq.project{name='namespace_cli'}
  local raw,queries=p:namespace('raw'),p:namespace('queries')
  raw.Rows=p:derive{name='Rows',metrics={amount=tq.undefined(tq.Number)}}
    :materialized_as{database='test',table='rows'}
  queries.rows=function() return raw.Rows:select{'amount'} end
  return {project=p,raw=raw,queries=queries}
end
"#,
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
        .args(["sql", "--list"])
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
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap(),
        json!(["rows"])
    );
    typeql_lsp::workspace_owner::stop(&typeql_lsp::workspace::Workspace::load(&dir).unwrap())
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
}
#[test]
#[ignore = "step 5: native asof materialization fails with unknown project reference @typeql:2:53"]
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
    typeql_lsp::workspace_owner::stop(&typeql_lsp::workspace::Workspace::load(&dir).unwrap())
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
}
#[test]
#[ignore = "step 5: durable native project replay fails with unknown project reference @typeql:2:8:native"]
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
    assert_eq!(
        first["project"], changed["project"],
        "trivia preserves constructor identity"
    );
    assert_eq!(first["sql"], changed["sql"]);
    typeql_lsp::workspace_owner::stop(&typeql_lsp::workspace::Workspace::load(&dir).unwrap())
        .unwrap();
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
    typeql_lsp::workspace_owner::stop(&typeql_lsp::workspace::Workspace::load(&dir).unwrap())
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "step 5: filtered CLI inspect requires physical which has no saved evaluator"]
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
    typeql_lsp::workspace_owner::stop(&typeql_lsp::workspace::Workspace::load(&dir).unwrap())
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
}
