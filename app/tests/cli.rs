use serde_json::json;
use std::{fs, path::Path, process::Command};
#[test]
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
