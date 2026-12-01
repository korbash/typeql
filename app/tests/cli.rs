use serde_json::json;
use std::{fs, path::Path, process::Command};
#[test]
fn ready_explorer_reopens_without_replaying_model_and_preserves_its_description() {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let dir = crate::temp_project::TempProject::new("typeql ready explorer");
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
    assert_eq!(crate::executions::module_executions(&dir, "demo.model"), 1);
    typeql_lsp::workspace_owner::stop(&workspace).unwrap();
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

fn deep_formula_check(depth: usize) -> (std::path::PathBuf, serde_json::Value) {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let dir = std::env::temp_dir().join(format!("typeql-deep-{depth}-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("typeql.json"),
        json!({"library":sdk,"entrypoint":"model"}).to_string(),
    )
    .unwrap();
    fs::write(
        dir.join("model.lua"),
        format!(
            "local tq=require('typeql')\nlocal ns=tq.namespace('deep')\ntq.set_default_namespace(ns)\ntq.use(ns)\nns.Item=tq.dimension()\nlocal Item=ns.Item\nItem:declare('amount',tq.Number);Item:declare('id',tq.Integer,{{inverse=true}});local t=Item:materialized_as{{database='fixture',table='ITEMS'}};t.ID=Item.id;t.AMOUNT=Item.amount;ns.ITEMS=t;Item:from{{ns.ITEMS}}\nlocal e=Item.amount for i=1,{depth} do e=e+1 end Item.big=e\nreturn Item\n"
        ),
    )
    .unwrap();
    let output = Command::new(crate::lsp_binary::lsp_test_binary())
        .arg("check")
        .current_dir(&dir)
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .env("TYPEQL_STORE_FILE", ":memory:")
        .env("TYPEQL_EXPLORER_AUTOSTART", "0")
        .env("TYPEQL_EDITOR_BRIDGE", "0")
        .env_remove("TYPEQL_ROOT")
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
        panic!(
            "{depth}: owner gave no report: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    let workspace = typeql_lsp::workspace::Workspace::load(&dir).unwrap();
    typeql_lsp::workspace_owner::stop(&workspace).unwrap();
    (dir, report)
}
fn nesting_error(dir: &Path) -> serde_json::Value {
    // The module stops where the chain passes the limit (review 8, 4.5).
    json!([{
        "code": "module_failure",
        "line": 8,
        "message": "formula nesting depth exceeds 1024",
        "path": dir.join("model.lua"),
    }])
}

/// Plans nest one level per operation and later stages walk input chains
/// recursively. A chain beyond the bound is a diagnostic, never a crashed owner.
#[test]
fn deep_formula_chains_build_or_report_a_nesting_diagnostic() {
    let (dir, report) = deep_formula_check(1000);
    assert_eq!(report["errors"], json!([]));
    assert!(report["cells"]["model"]
        .as_object()
        .unwrap()
        .keys()
        .any(|key| key.starts_with("deep::big\u{0}")));
    fs::remove_dir_all(dir).unwrap();
    let (dir, report) = deep_formula_check(10000);
    assert_eq!(report["errors"], nesting_error(&dir));
    fs::remove_dir_all(dir).unwrap();
}

/// 50000 operations are one large module: execution takes minutes (module
/// execution scales superlinearly with the number of declarations, see the
/// 3000-publication measurement), so this runs with the measurements.
#[test]
#[ignore = "measurement: 50000 chained operations in one module take minutes"]
fn fifty_thousand_chained_operations_report_the_nesting_diagnostic() {
    let (dir, report) = deep_formula_check(50000);
    assert_eq!(report["errors"], nesting_error(&dir));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn preview_compile_rejects_declaration_errors_like_sql_and_check() {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let dir = crate::temp_project::TempProject::new("typeql compile declaration failure");
    fs::write(
        dir.join("typeql.json"),
        json!({"library":sdk,"entrypoint":"project"}).to_string(),
    )
    .unwrap();
    fs::write(
        dir.join("project.lua"),
        r#"
local tq=require('typeql')
local out=tq.Unit:with_namespace(tq.namespace('output'))
out.bad=out:literal(1,tq.Integer)+'invalid'
return out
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
    let check = run(&["check"]);
    assert!(!check.status.success(), "{check:?}");
    let sql = run(&["sql"]);
    assert!(!sql.status.success(), "{sql:?}");
    let packet = json!({"selector":{"path":dir.join("project.lua")}}).to_string();
    let preview = run(&["preview", "--compile", &packet]);
    assert!(!preview.status.success(), "{preview:?}");
    assert_eq!(preview.stderr, sql.stderr);
    assert!(run(&["owner", "stop"]).status.success());
}
