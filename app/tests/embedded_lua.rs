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
        if let Ok(workspace) = typeql_lsp::workspace::Workspace::load(&self.0) {
            let _ = typeql_lsp::workspace_owner::stop(&workspace);
        }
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
fn explicit_scripts_keep_scoped_construction_errors_in_independent_namespaces() {
    let fixture=Fixture::new();
    let output=fixture.run(r#"
local tq=require('typeql')
local expect=require('spec.native_support')
local n=require('typeql.native')
local first,second=tq.namespace('first'),tq.namespace('second')
assert(first~=second,'independent namespace declarations must remain distinct')
tq.use('first',{prefix='first_'});tq.use('second',{prefix='second_'})
for _,ns in ipairs{first,second} do
 ns.Row=tq.dimension(tq.Number);local Row=ns.Row;ns.text=tq.metric(Row,tq.String)
 expect.raises('no metric missing_one',function() return ns.text.missing_one end)
 expect.raises('no metric missing_one',function() return ns.text.missing_one end)
 expect.raises('expected callback to fail',function() expect.raises(nil,function() return ns.text end) end)
 expect.raises('no metric missing_two',function() return ns.text.missing_two end)
 expect.raises('expected callback to fail',function()
  expect.raises(nil,function() expect.raises('no metric missing_three',function() return ns.text.missing_three end) end)
 end)
end
io.write('script-errors-ready\n')
"#);
    assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.stdout,b"script-errors-ready\n");
    let failed=fixture.run("local tq=require('typeql');local ns=tq.namespace('first');ns.Row=tq.dimension(tq.Number);ns.text=tq.metric(ns.Row,tq.String);tq.use(ns);local value=ns.Row.text.missing;require('typeql.native').request{operation='module_graph',method='validate'}");
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("no metric missing"),"{}",String::from_utf8_lossy(&failed.stderr));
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

#[test]
fn restored_callable_matching_fails_closed_and_preserves_global_shadowing() {
    let fixture = Fixture::new();
    let output = fixture.run(r#"
local N,J=require('typeql.native'),require('typeql.json')
local definitions=require('typeql.runtime.definitions')
local scope=require('typeql.dimensions.scope')
local sequence=0
local function run(source,upvalues,locals_for,expected)
 sequence=sequence+1
 local path=require('typeql.paths').absolute('candidate-'..sequence..'.lua')
 local file=assert(io.open(path,'w'));file:write(source);file:close()
 scope.set_source(path,source)
 local index=scope.binding_index(path)
 for i,candidate in ipairs(index.functions) do
  local values=locals_for(i)
  if values then
   local bindings=J.object()
   for name,value in pairs(values) do bindings[name]={value={kind='Literal',value=value},['local']=true} end
   N.request{operation='storage',method='lexical_put',path=path,offset=candidate.offset,ordinal=1,bindings=bindings,inputs=J.array(),last=true}
  end
 end
 local id=N.request{operation='allocate'}
 N.request{operation='storage',method='definition_put',id=id,definition={kind='Function',selector='chosen',path=path,line=1,last=1,parameters=J.array(),vararg=false,upvalues=J.array(upvalues)}}
 definitions.set_environment({wanted=17},require,nil,nil)
 local fn=definitions.get(id)
 local ok,value=pcall(definitions.call,fn)
 if expected then assert(ok and value==expected,tostring(value))
 else assert(not ok and tostring(value):find('ambiguous source binding',1,true),tostring(value)) end
end
local function both() return {wanted=41,other=99} end
for _,wrong in ipairs{
 "other + #('wanted')",
 "other --[[ wanted ]]",
 "({wanted=other}).wanted",
} do
 run('local first=function() return wanted end;local second=function() return '..wrong..' end',{'wanted'},both)
end
-- The first function uses a global; a later local of the same name must not
-- become its capture merely because a sibling's saved scope contains it.
local shadow='local first=function() return wanted end;local wanted=13;local second=function() return wanted end'
run(shadow,{'_ENV'},function(i) return i==1 and {} or {wanted=13} end,17)
-- Missing original scope cannot make a text-only false positive the winner.
run("local first=function() return wanted end;local second=function() return other + #('wanted') end",{'wanted'},function(i) if i==2 then return both() end end)
-- An explicit _ENV parameter invalidates the synthetic capture baseline.
run('local first=function(_ENV) return wanted end',{},function() return {} end)
io.write('callable-matching-ready\n')
"#);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"callable-matching-ready\n");
}

#[test]
fn cli_commands_isolate_user_modules_globals_files_and_specs() {
    let fixture = Fixture::new();
    // A valid saved entrypoint keeps the executor alive; a missing configured
    // model repeatedly fails rebuilding and tests process loss instead of handles.
    fs::write(fixture.0.join("typeql.json"), json!({"library":std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap(),"entrypoint":"third_party.project"}).to_string()).unwrap();
    fs::write(
        fixture.0.join("lua/third_party/project.lua"),
        "local tq=require('typeql');return function() return {project=tq.project()} end",
    )
    .unwrap();
    fs::write(
        fixture.0.join("lua/third_party/state.lua"),
        r#"
local count=0
return {
 bump=function() count=count+1;return count end,
 set=function() _G.command_leak='private';return true end,
 get=function() local ok,value=pcall(function() return _G.command_leak end);if ok then return value end;assert(value:find('undeclared global command_leak',1,true),value);return 'clean' end,
 pid=function() local file=assert(io.open('/proc/self/stat'));local line=file:read('*l');file:close();return tonumber(line:match('^%d+')) end,
}
"#,
    )
    .unwrap();
    fs::write(
        fixture.0.join("lua/third_party/spec.lua"),
        "describe('private',function() it('works',function() assert(true) end) end)",
    )
    .unwrap();
    let file = fixture.0.join("command.lua");
    fs::write(
        &file,
        "local ok,value=pcall(function() return _G.file_leak end);assert(not ok and value:find('undeclared global file_leak',1,true),tostring(value));_G.file_leak='private';return 'clean'",
    )
    .unwrap();
    let workspace = typeql_lsp::workspace::Workspace::load(&fixture.0).unwrap();
    let mut first = typeql_lsp::tool_bridge::Bridge::new(&workspace).unwrap();
    let first_module = first.module("third_party.state").unwrap();
    let first_counter = first.get(&first_module, "bump").unwrap();
    assert_eq!(first.call(&first_counter, vec![]).unwrap(), 1);
    assert_eq!(
        first.invoke("third_party.state", "set", vec![]).unwrap(),
        true
    );
    assert_eq!(
        first.request(json!({"op":"file","path":file})).unwrap(),
        "clean"
    );
    let names = first
        .request(json!({"op":"spec_load","module":"third_party.spec"}))
        .unwrap();
    assert_eq!(names, json!(["private / works"]));
    let mut second = typeql_lsp::tool_bridge::Bridge::new(&workspace).unwrap();
    let second_module = second.module("third_party.state").unwrap();
    let second_counter = second.get(&second_module, "bump").unwrap();
    assert_eq!(second.call(&second_counter, vec![]).unwrap(), 1);
    assert_eq!(
        second.invoke("third_party.state", "get", vec![]).unwrap(),
        "clean"
    );
    assert_eq!(
        second.request(json!({"op":"file","path":file})).unwrap(),
        "clean"
    );
    assert_eq!(
        second
            .request(json!({"op":"spec_load","module":"third_party.spec"}))
            .unwrap(),
        names
    );
    // A still-live transport keeps its genuine closures and module bindings.
    assert_eq!(first.call(&first_counter, vec![]).unwrap(), 2);
    assert_eq!(
        first.invoke("third_party.state", "get", vec![]).unwrap(),
        "private"
    );
    assert_eq!(
        first.request(json!({"op":"spec_run","index":1})).unwrap()["ok"],
        true
    );
    drop(first);
    drop(second);
    let mut third = typeql_lsp::tool_bridge::Bridge::new(&workspace).unwrap();
    assert_eq!(
        third.invoke("third_party.state", "bump", vec![]).unwrap(),
        1
    );
    assert_eq!(
        third.invoke("third_party.state", "get", vec![]).unwrap(),
        "clean"
    );
    #[cfg(target_os = "linux")]
    {
        let module = third.module("third_party.state").unwrap();
        let stale = third.get(&module, "bump").unwrap();
        let pid = third
            .invoke("third_party.state", "pid", vec![])
            .unwrap()
            .as_i64()
            .unwrap();
        assert!(pid > 1);
        assert_eq!(unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) }, 0);
        assert!(third.call(&stale, vec![]).is_err());
        let error = third.call(&stale, vec![]).unwrap_err();
        assert!(error.contains("unknown object"), "{error}");
    }
}

#[test]
fn explicit_script_binary_barriers_keep_owner_only_namespaces_outside_the_model_user_graph() {
    let fixture=Fixture::new();
    let output=fixture.run(r#"
local tq=require('typeql');local N=require('typeql.native');local S=require('typeql.dimensions.set')
local first,second=tq.namespace('first'),tq.namespace('second')
for _,ns in ipairs{first,second} do
 ns.Input=tq.dimension(tq.Number);local Input=ns.Input
 local a=tq.metric(Input,tq.Number);ns.a=a
 local value=a+1
 local before=N.transport_totals().construction_barriers
 N.construction_scope(function() assert(S.equal(tq.type_of(value),tq.Number)) end)
 assert(N.transport_totals().construction_barriers>before,'the native binary type barrier really executed')
end
io.write('raw-binary-barriers-ready\n')
"#);
    assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.stdout,b"raw-binary-barriers-ready\n");
}
