//! Vendored Lua runs only in the disposable worker process.
use crate::{engine_transport::Transport, protocol};
use mlua::{Function, Lua, LuaOptions, LuaSerdeExt, MultiValue, StdLib, Table, Value as LuaValue};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    io::{BufReader, Write},
    path::{Path, PathBuf},
    rc::Rc,
    time::Instant,
};
use typeql_core::CoreError;

pub const ABI: u64 = 3;
type Channel = Rc<RefCell<Transport>>;
struct CommandGuard(Rc<Cell<bool>>);
impl Drop for CommandGuard {
    fn drop(&mut self) {
        self.0.set(false);
    }
}
fn external(error: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::runtime(error.to_string())
}
fn memory_error(error: &mlua::Error) -> bool {
    match error {
        mlua::Error::MemoryError(_) => true,
        mlua::Error::CallbackError { cause, .. }
        | mlua::Error::BadArgument { cause, .. }
        | mlua::Error::WithContext { cause, .. } => memory_error(cause),
        _ => false,
    }
}
fn memory_value(value: &LuaValue) -> bool {
    match value {
        LuaValue::Error(error) => memory_error(error),
        LuaValue::String(text) => text.as_bytes().as_ref() == b"not enough memory",
        _ => false,
    }
}
fn failure(lua: &Lua, error: CoreError) -> mlua::Result<MultiValue> {
    Ok(MultiValue::from_vec(vec![
        LuaValue::Nil,
        lua.to_value(&error.to_string())?,
        lua.to_value(error.code())?,
    ]))
}
fn from_lua(lua: &Lua, value: LuaValue) -> mlua::Result<Value> {
    lua.from_value_with(value, mlua::DeserializeOptions::new())
        .map_err(|e| {
            if e.to_string().contains("recursive table") {
                external("cyclic Lua transport value")
            } else {
                e
            }
        })
}
pub struct Vm {
    lua: Lua,
    transport: Channel,
    exhausted: Rc<Cell<bool>>,
}
impl Vm {
    fn new(transport: Channel, redirect: bool) -> mlua::Result<Self> {
        // SDK declaration capture requires debug, including locals and upvalues.
        let lua = unsafe { Lua::unsafe_new_with(StdLib::ALL, LuaOptions::default()) };
        let exhausted = Rc::new(Cell::new(false));
        if std::env::var("TYPEQL_LSP_RESTRICT").as_deref() == Ok("1") {
            let limit = std::env::var("TYPEQL_LSP_MEMORY_LIMIT_BYTES")
                .ok()
                .and_then(|s| s.parse().ok())
                .filter(|n| *n >= 1024 * 1024)
                .unwrap_or(256 * 1024 * 1024);
            lua.set_memory_limit(limit)?;
            // A Lua pcall may catch the VM's allocation failure. Keep that
            // failure sticky so the surrounding semantic command cannot commit.
            let pcall: Function = lua.globals().get("pcall")?;
            let caught = exhausted.clone();
            lua.globals().set(
                "pcall",
                lua.create_function(move |_, args: MultiValue| {
                    let result = pcall.call::<MultiValue>(args);
                    if result.as_ref().is_err_and(memory_error)
                        || result.as_ref().is_ok_and(|values| {
                            values.front() == Some(&LuaValue::Boolean(false))
                                && values.get(1).is_some_and(memory_value)
                        })
                    {
                        caught.set(true);
                    }
                    result
                })?,
            )?;
            lua.load("local p=pcall;xpcall=function(fn,handler,...) local r=table.pack(p(fn,...));if r[1] then return table.unpack(r,1,r.n) end;local e=table.pack(p(handler,r[2]));return false,e[2] end").exec()?;
        }
        let module = lua.create_table()?;
        module.set("abi", ABI)?;
        let array = lua.array_metatable();
        array.raw_set("__metatable", LuaValue::Nil)?;
        array.raw_set("__typeql_json_kind", "array")?;
        module.set("array_metatable", array)?;
        module.set("null", lua.null())?;
        let channel = transport.clone();
        let heap = exhausted.clone();
        module.set(
            "request",
            lua.create_function(move |lua, input: LuaValue| {
                let request = match from_lua(lua, input) {
                    Ok(value) => value,
                    Err(error) => return failure(lua, CoreError::Invalid(error.to_string())),
                };
                if heap.get()
                    && !(request["operation"] == "storage" && request["method"] == "abort")
                {
                    let _ = channel
                        .borrow_mut()
                        .exchange(json!({"operation":"storage","method":"abort"}));
                    return failure(lua, CoreError::Limit("Lua heap limit exceeded".into()));
                }
                match channel.borrow_mut().request(request) {
                    Ok(value) => Ok(MultiValue::from_vec(vec![lua.to_value(&value)?])),
                    Err(error) => failure(lua, error),
                }
            })?,
        )?;
        let channel = transport.clone();
        let heap = exhausted.clone();
        let active = Rc::new(Cell::new(false));
        // Keep the protected call even if a project replaces the global pcall.
        let command_pcall: Function = lua.globals().get("pcall")?;
        module.set(
            "command",
            lua.create_function(move |lua, function: Function| {
                if active.replace(true) {
                    let mut values =
                        failure(lua, CoreError::Invalid("nested semantic command".into()))?;
                    values.pop_front();
                    values.push_front(LuaValue::Boolean(false));
                    return Ok(values);
                }
                let _guard = CommandGuard(active.clone());
                if let Err(error) = channel
                    .borrow_mut()
                    .exchange(json!({"operation":"storage","method":"begin"}))
                {
                    let mut values = failure(lua, error)?;
                    values.pop_front();
                    values.push_front(LuaValue::Boolean(false));
                    return Ok(values);
                }
                let result = command_pcall.call::<MultiValue>(function);
                let success = result
                    .as_ref()
                    .is_ok_and(|values| values.front() == Some(&LuaValue::Boolean(true)))
                    && !heap.get();
                if success {
                    let committed = channel
                        .borrow_mut()
                        .exchange(json!({"operation":"storage","method":"commit"}));
                    if let Err(error) = committed {
                        let _ = channel
                            .borrow_mut()
                            .exchange(json!({"operation":"storage","method":"abort"}));
                        let mut values = failure(lua, error)?;
                        values.pop_front();
                        values.push_front(LuaValue::Boolean(false));
                        return Ok(values);
                    }
                    result
                } else {
                    let _ = channel
                        .borrow_mut()
                        .exchange(json!({"operation":"storage","method":"abort"}));
                    if heap.get() {
                        let mut values =
                            failure(lua, CoreError::Limit("Lua heap limit exceeded".into()))?;
                        values.pop_front();
                        values.push_front(LuaValue::Boolean(false));
                        Ok(values)
                    } else {
                        result
                    }
                }
            })?,
        )?;
        module.set("scope_index",lua.create_function(|lua,(path,bindings):(String,bool)| {
            let source=std::fs::read_to_string(path).map_err(external)?;
            let value=if bindings {json!({"scopes":crate::syntax::lexical_scopes(&source).map_err(external)?,"offsets":crate::syntax::probe_offsets(&source).map_err(external)?,"functions":crate::syntax::callable_bindings(&source).map_err(external)?})}else{serde_json::to_value(crate::syntax::lexical_scopes(&source).map_err(external)?).map_err(external)?};
            lua.to_value(&value)
        })?)?;
        module.set(
            "run_process",
            lua.create_function(
                |_, (binary, args, input): (String, Vec<String>, mlua::String)| {
                    use std::process::{Command, Stdio};
                    let mut child = Command::new(binary)
                        .args(args)
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::piped())
                        .spawn()
                        .map_err(external)?;
                    let mut stdin = child.stdin.take().unwrap();
                    let input = input.as_bytes().to_vec();
                    let writer = std::thread::spawn(move || stdin.write_all(&input));
                    let output = child.wait_with_output().map_err(external)?;
                    let _ = writer.join();
                    if !output.status.success() {
                        return Err(external(format!(
                            "helper failed ({}): {}",
                            output.status,
                            String::from_utf8_lossy(&output.stderr)
                        )));
                    }
                    String::from_utf8(output.stdout).map_err(external)
                },
            )?,
        )?;
        let package: Table = lua.globals().get("package")?;
        let preload: Table = package.get("preload")?;
        preload.set(
            "typeql._host",
            lua.create_function(move |_, ()| Ok(module.clone()))?,
        )?;
        package.set("cpath", "")?;
        // Only pure Lua searchers remain. Dynamic C modules are unsupported.
        let fields = [
            "config",
            "cpath",
            "loaded",
            "path",
            "preload",
            "searchers",
            "searchpath",
        ];
        let keys = package
            .clone()
            .pairs::<String, LuaValue>()
            .map(|entry| entry.map(|(key, _)| key))
            .collect::<mlua::Result<Vec<_>>>()?;
        for key in keys {
            if !fields.contains(&key.as_str()) {
                package.raw_set(key, LuaValue::Nil)?;
            }
        }
        lua.load("package.searchers[3]=function(name) return '\\n\\tTypeQL: C modules are not supported: '..name end;package.searchers[4]=nil").exec()?;
        let library = std::env::var("TYPEQL_LIBRARY_ROOT")
            .map_err(external)?
            .replace('\\', "/");
        let root = std::env::var("TYPEQL_ROOT")
            .map_err(external)?
            .replace('\\', "/");
        let mut paths = vec![
            format!("{library}/lua/?.lua"),
            format!("{library}/lua/?/init.lua"),
            format!("{root}/lua/?.lua"),
            format!("{root}/lua/?/init.lua"),
            format!("{root}/?.lua"),
            format!("{root}/?/init.lua"),
            format!("{library}/?.lua"),
        ];
        if let Ok(path) = std::env::var("LUA_PATH") {
            paths.push(path);
        }
        paths.push(package.get::<String>("path")?);
        package.set("path", paths.join(";"))?;
        if redirect {
            lua.load("io.stdout=io.stderr;io.output(io.stderr);print=function(...) local v={};for i=1,select('#',...) do v[i]=tostring(select(i,...)) end;io.stderr:write(table.concat(v,'\\t'),'\\n') end").exec()?;
        }
        // Compile the SDK before a request arrives, without running declarations.
        let mut files = Vec::new();
        lua_files(&PathBuf::from(library).join("lua"), &mut files).map_err(external)?;
        let compiled = lua.create_table()?;
        for path in files {
            let name = crate::platform::normalized(&path);
            let source = std::fs::read(&path).map_err(external)?;
            compiled.set(
                name.clone(),
                lua.load(&source)
                    .set_name(format!("@{name}"))
                    .into_function()?,
            )?;
        }
        lua.load("local cache=...;local searcher=package.searchers[2];package.searchers[2]=function(name) local file=package.searchpath(name,package.path);if file and cache[file] then return cache[file],file end;return searcher(name) end").call::<()>(compiled)?;
        Ok(Self {
            lua,
            transport,
            exhausted,
        })
    }
    fn evaluate(&self, message: Value) -> Value {
        let start = Instant::now();
        if let Some(engine) = message["engine"].as_u64() {
            self.transport.borrow_mut().bind(engine);
        }
        let result = (|| -> mlua::Result<Value> {
            let evaluate: Function = self
                .lua
                .load("return require('typeql.runtime.lsp_request').evaluate")
                .eval()?;
            let value: LuaValue = evaluate.call(self.lua.to_value(&message)?)?;
            if self.exhausted.get() {
                return Err(external("Lua heap limit exceeded"));
            }
            from_lua(&self.lua, value)
        })();
        let mut response=result.unwrap_or_else(|e|json!({"ok":false,"error":e.to_string(),"code":if self.exhausted.get() || matches!(e,mlua::Error::MemoryError(_)){"resource-limit"}else{"invalid-request"}}));
        response["transport"] = serde_json::to_value(&self.transport.borrow().totals).unwrap();
        response["transport"]["wall_ns"] = json!(start.elapsed().as_nanos() as u64);
        response
    }
}
fn lua_files(path: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            lua_files(&entry.path(), files)?;
        } else if entry.path().extension().is_some_and(|s| s == "lua") {
            files.push(entry.path());
        }
    }
    Ok(())
}
pub fn check_files(files: &[String]) -> Result<i32, String> {
    let lua = unsafe { Lua::unsafe_new_with(StdLib::ALL, LuaOptions::default()) };
    for path in files {
        lua.load(std::fs::read(path).map_err(|e| e.to_string())?)
            .set_name(format!("@{path}"))
            .into_function()
            .map_err(|e| e.to_string())?;
    }
    Ok(0)
}
pub fn run(arguments: &[String]) -> Result<i32, String> {
    let channel = Rc::new(RefCell::new(Transport::open().map_err(|e| e.to_string())?));
    if arguments.first().is_some_and(|s| s == "--run") {
        let vm = Vm::new(channel, false).map_err(|e| e.to_string())?;
        let args = vm.lua.create_table().map_err(|e| e.to_string())?;
        for (i, arg) in arguments[1..].iter().enumerate() {
            args.set(i + 1, arg.clone()).map_err(|e| e.to_string())?;
        }
        vm.lua
            .globals()
            .set("arg", args)
            .map_err(|e| e.to_string())?;
        let library = std::env::var("TYPEQL_LIBRARY_ROOT").map_err(|e| e.to_string())?;
        let path = Path::new(&library).join("lua/typeql/runtime/run.lua");
        vm.lua
            .load(std::fs::read(&path).map_err(|e| e.to_string())?)
            .set_name(format!("@{}", crate::platform::normalized(&path)))
            .exec()
            .map_err(|e| e.to_string())?;
        return Ok(0);
    }
    let mut input = BufReader::new(std::io::stdin());
    let mut output = std::io::stdout();
    let vm = Vm::new(channel.clone(), true).map_err(|e| e.to_string())?;
    if arguments.first().is_some_and(|s| s == "--bridge") {
        let evaluate: Function = vm
            .lua
            .load("return require('typeql.runtime.cli_request')")
            .eval()
            .map_err(|e| e.to_string())?;
        while let Some(message) = protocol::read_message(&mut input)? {
            let response = evaluate
                .call::<LuaValue>(vm.lua.to_value(&message).map_err(|e| e.to_string())?)
                .and_then(|v| from_lua(&vm.lua, v));
            protocol::write_message(
                &mut output,
                &response.unwrap_or_else(|e| json!({"error":e.to_string()})),
            )?;
        }
    } else if let Some(message) = protocol::read_message(&mut input)? {
        protocol::write_message(&mut output, &vm.evaluate(message))?;
    }
    Ok(0)
}
