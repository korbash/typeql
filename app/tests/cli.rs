use serde_json::json;
use std::{fs, path::Path, process::Command};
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
