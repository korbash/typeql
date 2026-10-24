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
        fs::write(root.join("lua/third_party/c_module.so"), b"unsupported").unwrap();
        Self(root)
    }
    fn run(&self, source: &str) -> std::process::Output {
        self.policy(source, false)
    }
    fn policy(&self, source: &str, restricted: bool) -> std::process::Output {
        let script = self.0.join("script.lua");
        fs::write(&script, source).unwrap();
        Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
            .current_dir(&self.0)
            .args(["--run", "script.lua", "argument with spaces"])
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_LSP_RESTRICT", if restricted { "1" } else { "0" })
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
assert(not ok and tostring(err):find('not found',1,true) and not tostring(err):find('C modules are not supported',1,true))
ok,err=pcall(require,'third_party.c_module')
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
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            typeql_core::ENGINE_HASH
        );
    }
}

#[test]
fn scope_index_uses_supplied_text_for_a_file_that_does_not_exist() {
    let fixture = Fixture::new();
    let output = fixture.run(
        r#"
local N=require('typeql.native')
local source='local first=1\nlocal function added(value) return first+value end\n'
local index=N.scope_index('unused','never-created.lua',true,source)
assert(#index.functions==1 and #index.offsets>0)
assert(index.functions[1].expression:find('first+value',1,true))
assert(#N.scope_index('unused','never-created.lua',false,source)>0)
assert(io.open('never-created.lua','rb')==nil)
io.write('virtual-scopes-ready')
"#,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"virtual-scopes-ready");
}

#[test]
fn transport_rejects_lossy_lua_values_and_preserves_json_markers() {
    let fixture = Fixture::new();
    let output=fixture.run(r#"
local N,J=require('typeql.native'),require('typeql.json')
local invalid={{1,2,name='x'},{1,nil,3},{[1]=1,[2]=2,[4]=4},0/0,math.huge,-math.huge,J.object{[1]=1}}
local deep={};local t=deep;for i=1,130 do t.next={};t=t.next end;invalid[#invalid+1]=deep
for _,v in ipairs(invalid) do
 local ok,e=pcall(N.request,{operation='storage',method='identity',kind='bad',parts=v,distinct=false})
 assert(not ok and N.error_code(e)=='invalid-request',tostring(e))
end
local id=N.request{operation='allocate'}
N.request{operation='storage',method='definition_put',id=id,definition={kind='Literal',value={a=J.array(),o=J.object(),n=J.null}}}
local value=N.request{operation='storage',method='definition_get',id=id}.value
assert(type(value.n)=='table' and #value.n==0 and next(value.n)==nil)
for _ in pairs(value.n) do error('nonempty null') end
for _ in ipairs(value.n) do error('nonempty null') end
assert(value.n==J.null and J.encode(value.a)=='[]' and J.encode(value.o)=='{}')
"#);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
#[cfg(unix)]
#[test]
fn cli_run_reads_from_its_foreground_terminal() {
    use std::{
        io::{Read, Write},
        os::{fd::FromRawFd, unix::process::CommandExt},
        time::{Duration, Instant},
    };
    let fixture = Fixture::new();
    fs::write(
        fixture.0.join("script.lua"),
        "io.write('ready>');io.flush();print('received:'..assert(io.read()))",
    )
    .unwrap();
    let mut master = -1;
    let mut slave = -1;
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
            )
        },
        0
    );
    let mut terminal = unsafe { fs::File::from_raw_fd(master) };
    let slave = unsafe { fs::File::from_raw_fd(slave) };
    let mut command = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"));
    command
        .current_dir(&fixture.0)
        .args(["--run", "script.lua"])
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave.try_clone().unwrap());
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn().unwrap();
    drop(command);
    drop(slave);
    terminal.write_all(b"hello-terminal\n").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("CLI stopped while reading terminal");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let mut output = String::new();
    let _ = terminal.read_to_string(&mut output);
    assert!(
        status.success() && output.contains("received:hello-terminal"),
        "{status}: {output}"
    );
}

#[test]
fn restricted_protected_calls_preserve_tracebacks_and_coroutine_yields() {
    let fixture = Fixture::new();
    let output = fixture.policy(
        r#"
local function original_failure() error('traceback-fixture') end
local ok,err=xpcall(original_failure,debug.traceback)
assert(not ok and err:find('in function <script.lua:2>',1,true),err)
local co=coroutine.create(function()
 local success,value=pcall(function() coroutine.yield('suspended');return 42 end)
 assert(success and value==42)
end)
local success,value=coroutine.resume(co);assert(success and value=='suspended')
assert(coroutine.resume(co))
"#,
        true,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
