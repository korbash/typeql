use serde_json::json;
use std::{fs, path::PathBuf, process::Command};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("typeql-embedded-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("lua/third_party")).unwrap();
        fs::create_dir_all(root.join(".typeql/lua/third_party")).unwrap();
        let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap();
        fs::write(root.join("typeql.json"), json!({"library":sdk}).to_string()).unwrap();
        fs::write(root.join(".typeql/lua/third_party/pure.lua"), "return {answer=42}").unwrap();
        fs::write(root.join(".typeql/lua/third_party/c_module.so"), b"unsupported").unwrap();
        Self(root)
    }
    fn run(&self, source: &str) -> std::process::Output {
        self.policy(source, false)
    }
    fn policy(&self, source: &str, restricted: bool) -> std::process::Output {
        fs::create_dir_all(self.0.join(".typeql")).unwrap();
        let script = self.0.join(".typeql/script.lua");
        fs::write(&script, source).unwrap();
        Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
            .current_dir(&self.0)
            .args(["--run", ".typeql/script.lua", "argument with spaces"])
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
        if let Ok(workspace) = typeql_lsp::workspace::Workspace::load(&self.0) {
            let _ = typeql_lsp::workspace_owner::stop(&workspace);
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn embedded_runtime_preserves_data_debug_and_pure_lua_without_external_tools() {
    let fixture = Fixture::new();
    fs::write(fixture.0.join("lua/third_party/model.lua"), "return 42").unwrap();
    let output=fixture.run(r#"
assert(require('third_party.pure').answer==42)
local loaded,model=pcall(require,'third_party.model')
assert(not loaded and tostring(model):find('not found',1,true))
assert(type(debug.getupvalue)=='function' and package.cpath=='')
local ok,err=pcall(require,'missing_c_module')
assert(not ok and tostring(err):find('not found',1,true) and not tostring(err):find('C modules are not supported',1,true))
ok,err=pcall(require,'third_party.c_module')
assert(not ok and tostring(err):find('C modules are not supported',1,true))
local N,J=require('typeql.native'),require('typeql.json')
local ran=false
local nested,nested_error=pcall(N.command,function() ran=true end)
assert(not nested and not ran and N.error_code(nested_error)=='invalid-request')
local path=debug.getinfo(1,'S').source:sub(2)
local output={kind='Container',value={path=J.array(),entries=J.array{{{String='flag'},{kind='Literal',value=false}}}}}
local saved=N.request{operation='storage',method='module_save',name='transport_fixture',path=path,
  output=output,callables=J.object(),conservative=J.array()}
assert(saved.value.entries[1][2].value==false)
N.request{operation='storage',method='stats'}
local caught=pcall(N.request,{operation='invalid-fixture-operation'})
assert(not caught)
assert(N.request{operation='storage',method='module_callable',key={module='transport_fixture',selector='absent'}}==J.null)
assert(J.encode(J.array())=='[]' and J.encode(J.object())=='{}')
local cyclic={};cyclic.self=cyclic
ok,err=pcall(N.request,{operation='storage',method='module_get',name='transport_probe',path=path,extra=cyclic})
assert(not ok and N.error_code(err)=='invalid-request')
assert(arg[0]=='.typeql/script.lua' and arg[1]=='argument with spaces')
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
fn explicit_scripts_keep_independent_namespaces_and_check_reports_semantic_errors() {
    let fixture = Fixture::new();
    let output = fixture.run(
        r#"

local first,second=tq.namespace('first'),tq.namespace('second')
assert(first~=second,'independent namespace declarations must remain distinct')
tq.use('first',{prefix='first_'});tq.use('second',{prefix='second_'})
for _,ns in ipairs{first,second} do
 ns.Row=tq.dimension{key=tq.Integer};local Row=ns.Row:with_namespace(ns);Row:declare('text',tq.String)
 Row.upper=Row.text:upper()
end
io.write('script-errors-ready\n')
"#,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"script-errors-ready\n");
    fs::write(
        fixture.0.join("project.lua"),
        "local ns=tq.namespace('first');ns.Row=tq.dimension{key=tq.Integer};ns.Row:with_namespace(ns):declare('text',tq.String);tq.use(ns);local value=ns.Row.text.missing;return true",
    )
    .unwrap();
    let failed = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
        .current_dir(&fixture.0)
        .args(["check"])
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .env_remove("TYPEQL_ROOT")
        .env_remove("TYPEQL_STORE_FILE")
        .output()
        .unwrap();
    assert_eq!(failed.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert!(
        crate::diagnostic_messages::has_error(&report, "no metric missing"),
        "{report}"
    );
}
#[test]
fn semantic_commands_keep_their_protected_call_after_global_replacement() {
    let fixture = Fixture::new();
    fs::write(fixture.0.join("project.lua"), "return true").unwrap();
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
    fs::write(
        fixture.0.join("lua/third_party/spec.lua"),
        r#"
local protected=require('third_party.protected')
it('replaces pcall',function() assert(protected.replace()==42) end)
it('keeps invoking callbacks',function() assert(protected.answer()==43) end)
it('reports failed callbacks',function() protected.fail() end)
"#,
    )
    .unwrap();
    let workspace = typeql_lsp::workspace::Workspace::load(&fixture.0).unwrap();
    let mut bridge = typeql_lsp::tool_bridge::Bridge::new(&workspace).unwrap();
    assert_eq!(
        load_specs(&mut bridge),
        json!([
            "replaces pcall",
            "keeps invoking callbacks",
            "reports failed callbacks"
        ])
    );
    assert_eq!(run_spec(&mut bridge, 1)["ok"], true);
    assert_eq!(run_spec(&mut bridge, 2)["ok"], true);
    let failure = run_spec(&mut bridge, 3);
    assert_eq!(failure["ok"], false);
    let message = failure["error"]
        .as_str()
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .rsplit_once(": ")
        .map(|(_, message)| message);
    assert_eq!(message, Some("expected callback failure"), "{failure}");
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
fn transport_rejects_lossy_lua_values_and_preserves_json_markers() {
    let fixture = Fixture::new();
    let output=fixture.run(r#"
local N,J=require('typeql.native'),require('typeql.json')
local path=debug.getinfo(1,'S').source:sub(2)
local invalid={{1,2,name='x'},{1,nil,3},{[1]=1,[2]=2,[4]=4},0/0,math.huge,-math.huge,J.object{[1]=1}}
local deep={};local t=deep;for i=1,130 do t.next={};t=t.next end;invalid[#invalid+1]=deep
for _,v in ipairs(invalid) do
 local ok,e=pcall(N.request,{operation='storage',method='module_get',name='transport_probe',path=path,extra=v})
 assert(not ok and N.error_code(e)=='invalid-request',tostring(e))
end
for _,request in ipairs({
 {operation='storage',method='module_get',name='transport_probe',path=path,extra='unexpected'},
 {operation='storage',method='input_versions',extra='unexpected'},
 {operation='module_graph',method='append',records=J.array(),extra='unexpected'},
 {operation='storage',method='module_callable',key={module='missing',selector='absent',extra='unexpected'}},
}) do
 local ok,e=pcall(N.request,request)
 assert(not ok and N.error_code(e)=='invalid-request' and tostring(e):find('unknown field',1,true),tostring(e))
end
local missing=N.request{operation='storage',method='module_callable',key={module='missing',selector='absent'}}
assert(type(missing)=='table' and #missing==0 and next(missing)==nil)
for _ in pairs(missing) do error('nonempty null') end
for _ in ipairs(missing) do error('nonempty null') end
assert(missing==J.null and J.encode(J.array())=='[]' and J.encode(J.object())=='{}')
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
    // Only the configured stdio clones belong to the foreground child. An
    // explicitly retained workspace owner must not inherit the extra PTY FDs.
    for fd in [master, slave] {
        assert_eq!(
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) },
            0
        );
    }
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
    let flags = unsafe { libc::fcntl(master, libc::F_GETFL) };
    assert!(flags >= 0);
    assert_eq!(
        unsafe { libc::fcntl(master, libc::F_SETFL, flags | libc::O_NONBLOCK) },
        0
    );
    let read_deadline = Instant::now() + Duration::from_secs(10);
    let mut output = String::new();
    let mut bytes = [0; 1024];
    loop {
        match terminal.read(&mut bytes) {
            Ok(0) => break,
            Ok(n) => {
                output.push_str(&String::from_utf8_lossy(&bytes[..n]));
                if output.contains("received:hello-terminal") {
                    break;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(error) if error.raw_os_error() == Some(libc::EIO) => break,
            Err(error) => panic!("terminal read: {error}"),
        }
        assert!(
            Instant::now() < read_deadline,
            "terminal output deadline: {output}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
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
assert(not ok and err:find('in function <.typeql/script.lua:2>',1,true),err)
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

fn load_specs(bridge: &mut typeql_lsp::tool_bridge::Bridge) -> serde_json::Value {
    bridge
        .request(json!({"op":"spec_load","module":"third_party.spec"}))
        .unwrap()
}

fn run_spec(bridge: &mut typeql_lsp::tool_bridge::Bridge, index: usize) -> serde_json::Value {
    bridge
        .request(json!({"op":"spec_run","index":index}))
        .unwrap()
}

#[test]
fn cli_spec_commands_isolate_modules_and_globals_and_reject_stale_indices() {
    let fixture = Fixture::new();
    let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    fs::write(
        fixture.0.join("typeql.json"),
        json!({"library":sdk}).to_string(),
    )
    .unwrap();
    fs::write(fixture.0.join("lua/third_party/project.lua"), "return true").unwrap();
    fs::write(
        fixture.0.join("lua/third_party/state.lua"),
        r#"
local count=0
return function(expected)
  count=count+1
  assert(count==expected)
end
"#,
    )
    .unwrap();
    fs::write(
        fixture.0.join("lua/third_party/file.lua"),
        r#"
local ok,message=pcall(function() return _G.command_leak end)
assert(not ok and message:find('undeclared global command_leak',1,true),tostring(message))
_G.command_leak='private'
return true
"#,
    )
    .unwrap();
    fs::write(
        fixture.0.join("lua/third_party/spec.lua"),
        r#"
local bump=require('third_party.state')
describe('private',function()
  it('starts with clean state',function()
    bump(1)
    local ok,message=pcall(function() return _G.command_leak end)
    assert(not ok and message:find('undeclared global command_leak',1,true),tostring(message))
    assert(require('third_party.file'))
    _G.command_leak='private'
  end)
  it('retains live closures',function()
    bump(2)
    assert(_G.command_leak=='private')
  end)
  it('writes the worker pid',function()
    local info=assert(io.open('/proc/self/stat'))
    local pid=info:read('*l'):match('^%d+')
    info:close()
    local file=assert(io.open('spec-pid','w'))
    file:write(pid)
    file:close()
  end)
end)
"#,
    )
    .unwrap();
    let workspace = typeql_lsp::workspace::Workspace::load(&fixture.0).unwrap();
    let mut first = typeql_lsp::tool_bridge::Bridge::new(&workspace).unwrap();
    let names = load_specs(&mut first);
    assert_eq!(
        names,
        json!([
            "private / starts with clean state",
            "private / retains live closures",
            "private / writes the worker pid"
        ])
    );
    assert_eq!(run_spec(&mut first, 1)["ok"], true);
    let mut second = typeql_lsp::tool_bridge::Bridge::new(&workspace).unwrap();
    assert_eq!(load_specs(&mut second), names);
    assert_eq!(run_spec(&mut second, 1)["ok"], true);
    let continued = run_spec(&mut first, 2);
    assert_eq!(continued["ok"], true, "{continued}");
    drop((first, second));
    let mut third = typeql_lsp::tool_bridge::Bridge::new(&workspace).unwrap();
    assert_eq!(load_specs(&mut third), names);
    assert_eq!(run_spec(&mut third, 1)["ok"], true);
    #[cfg(target_os = "linux")]
    {
        assert_eq!(run_spec(&mut third, 3)["ok"], true);
        let pid = fs::read_to_string(fixture.0.join("spec-pid"))
            .unwrap()
            .parse::<libc::pid_t>()
            .unwrap();
        assert!(pid > 1);
        assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
        let request = || json!({"op":"spec_run","index":2});
        assert!(third.request(request()).is_err());
        let error = third.request(request()).unwrap_err();
        let message = error
            .lines()
            .next()
            .unwrap()
            .rsplit_once(": ")
            .map(|(_, message)| message);
        assert_eq!(message, Some("unknown specification index"), "{error}");
        assert_eq!(load_specs(&mut third), names);
        assert_eq!(run_spec(&mut third, 1)["ok"], true);
    }
}

#[test]
fn sdk_file_facts_require_the_executing_frame_and_loaders_reject_bytecode() {
    let fixture = Fixture::new();
    let output = fixture.run(
        r#"

local N=require('typeql.native')
local declarations=require('typeql.runtime.declarations')
local root=os.getenv('TYPEQL_ROOT')
local function relative(text)
  local first,last=text:find(root,1,true)
  if first then return text:sub(1,first-1)..'<root>'..text:sub(last+1) end
  return text
end
local ns=tq.namespace('forged')
ns.Row=tq.dimension{key=tq.Integer}
declarations.flush()
local other=root..'/other.lua'
for _,record in ipairs{
  function() declarations.default_namespace(other,true,ns) end,
  function() declarations.file_scope(other,require('typeql.json').array()) end,
  function() declarations.publish_metric(ns.Row,'x',1,nil,other,false) end,
} do
  local ok,err=pcall(function() record();declarations.flush() end)
  io.write(tostring(ok),' ',ok and '' or N.error_cause(err),'\n')
end
local file=assert(io.open(root..'/.typeql/lua/third_party/compiled.lua','wb'))
file:write(string.dump(function() return 1 end));file:close()
local ok,err=pcall(require,'third_party.compiled')
io.write(tostring(ok),' ',relative(tostring(err)),'\n')
local _,loadfile_error=loadfile(root..'/.typeql/lua/third_party/compiled.lua','b')
io.write(tostring(loadfile_error),'\n')
local _,load_error=load(string.dump(function() end),'dump','b')
io.write(tostring(load_error),'\n')
"#,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "false Lua file fact is not attested by the executing frame: default_namespace\n\
false Lua file fact is not attested by the executing frame: file_scope\n\
false Lua file fact is not attested by the executing frame: formula\n\
false error loading module 'third_party.compiled' from file '<root>/.typeql/lua/third_party/compiled.lua':\n\
\tattempt to load a binary chunk (mode is 't')\n\
attempt to load a binary chunk (mode is 't')\n\
attempt to load a binary chunk (mode is 't')\n"
    );
}
