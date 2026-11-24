use serde_json::json;
use std::{fs, path::Path, process::Command};
#[test]
fn ready_explorer_reopens_without_replaying_model_and_preserves_its_description() {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let dir = std::env::temp_dir().join(format!("typeql ready explorer {}", uuid::Uuid::new_v4()));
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
local marker=assert(io.open(os.getenv('TYPEQL_ROOT')..'/executions.txt','a'))
marker:write('run\n');marker:close()
local ns=tq.namespace('core')
ns.Rows=tq.dimension()
local Rows=ns.Rows:with_namespace(ns)
--- Verified amount
Rows:declare('amount',tq.Number)
return Rows
"#,
    )
    .unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
            .args(args)
            .current_dir(&dir)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env_remove("TYPEQL_ROOT")
            .output()
            .unwrap()
    };
    let read = |args: &[&str]| {
        let out = run(args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let first = read(&["preview", "core.Rows", "--inspect"]);
    assert_eq!(first["kind"], "dimension");
    assert!(first["columns"]
        .as_array()
        .unwrap()
        .iter()
        .any(|column| column["name"] == "amount"));
    let file = read(&["inspect", "lua/demo/model.lua", "--json"]);
    assert_eq!(file["columns"], first["columns"]);
    let metric = read(&["inspect", "core.amount", "--json"]);
    assert_eq!(metric["type"]["name"], "Number");
    assert_eq!(metric["description"], "Verified amount");
    let invalid = run(&["inspect", "core.Rows", "--unknown-option"]);
    assert!(!invalid.status.success());
    assert_eq!(
        String::from_utf8_lossy(&invalid.stderr),
        "typeql-lsp: usage: typeql inspect FILE.lua|NAMESPACE.NAME [--json]\n"
    );
    let workspace = typeql_lsp::workspace::Workspace::load(&dir).unwrap();
    typeql_lsp::workspace_owner::stop(&workspace).unwrap();
    assert_eq!(first, read(&["preview", "core.Rows", "--inspect"]));
    assert_eq!(
        fs::read_to_string(dir.join("executions.txt")).unwrap(),
        "run\n"
    );
    typeql_lsp::workspace_owner::stop(&workspace).unwrap();
    fs::remove_dir_all(dir).unwrap();
}
// Removed separate query-list entity: saved entrypoint SQL and owner failures
// execute in declarations_api::h_cli_sql and target_acceptance::C4.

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
