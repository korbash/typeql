use serde_json::json;
use std::{fs, path::PathBuf, process::Command};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("typeql-embedded-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("lua/third_party")).unwrap();
        let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap();
        fs::write(root.join("typeql.json"), json!({"library":sdk}).to_string()).unwrap();
        fs::write(root.join("lua/third_party/pure.lua"), "return {answer=42}").unwrap();
        Self(root)
    }
    fn run(&self, source: &str) -> std::process::Output {
        let script = self.0.join("script.lua");
        fs::write(&script, source).unwrap();
        Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
            .current_dir(&self.0)
            .args(["--run", "script.lua", "argument with spaces"])
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("PATH", self.0.join("empty-path"))
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_LIBRARY_ROOT")
            .env_remove("TYPEQL_STORE_FILE")
            .output()
            .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn embedded_runtime_preserves_data_debug_and_pure_lua_without_external_tools() {
    let fixture = Fixture::new();
    let output=fixture.run(r#"
assert(require('third_party.pure').answer==42)
assert(type(debug.getupvalue)=='function' and package.cpath=='')
local ok,err=pcall(require,'missing_c_module')
assert(not ok and tostring(err):find('C modules are not supported',1,true))
local N,J=require('typeql.native'),require('typeql.json')
local ran=false
local nested,nested_error=pcall(N.command,function() ran=true end)
assert(not nested and not ran and N.error_code(nested_error)=='invalid-request')
N.request{operation='diagnostics',enabled=true}
local id=N.request{operation='allocate'}
assert(N.request{operation='diagnostics'}.rust_allocations>0)
local data={array=J.array(),object=J.object(),flag=false,nothing=J.null}
assert(N.request{operation='storage',method='definition_put',id=id,definition={kind='Literal',value=data}}==id)
local caught=pcall(N.request,{operation='invalid-fixture-operation'})
assert(not caught)
local saved=N.request{operation='storage',method='definition_get',id=id}.value
assert(J.encode(saved.array)=='[]' and J.encode(saved.object)=='{}')
assert(saved.flag==false and saved.nothing==J.null)
local cyclic={};cyclic.self=cyclic
ok,err=pcall(N.request,{operation='metrics',method='source_key',left=cyclic})
assert(not ok and N.error_code(err)=='invalid-request')
assert(arg[0]=='script.lua' and arg[1]=='argument with spaces')
io.write('embedded-ready\n')
"#);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"embedded-ready\n");
}
#[test]
fn script_exit_code_and_stdout_pass_through_the_host() {
    let fixture = Fixture::new();
    let output = fixture.run("io.write('script-output');io.flush();os.exit(17)");
    assert_eq!(output.status.code(), Some(17));
    assert_eq!(output.stdout, b"script-output");
}
#[test]
fn semantic_commands_keep_their_protected_call_after_global_replacement() {
    let fixture = Fixture::new();
    fs::write(
        fixture.0.join("lua/third_party/protected.lua"),
        r#"
return {
  replace=function() pcall=function() return true,'skipped callback' end;return 42 end,
  answer=function() return 43 end,
  fail=function() error('expected callback failure') end,
}
"#,
    )
    .unwrap();
    let workspace = typeql_lsp::workspace::Workspace::load(&fixture.0).unwrap();
    let mut bridge = typeql_lsp::tool_bridge::Bridge::new(&workspace).unwrap();
    assert_eq!(
        bridge
            .invoke("third_party.protected", "replace", vec![])
            .unwrap(),
        42
    );
    assert_eq!(
        bridge
            .invoke("third_party.protected", "answer", vec![])
            .unwrap(),
        43
    );
    assert!(bridge
        .invoke("third_party.protected", "fail", vec![])
        .unwrap_err()
        .contains("expected callback failure"));
}
#[test]
fn engine_identity_is_a_stable_build_constant() {
    for _ in 0..2 {
        let output = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
            .arg("--engine-hash")
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            typeql_core::ENGINE_HASH
        );
    }
}
