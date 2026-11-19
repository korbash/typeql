//! Vendored Lua runs in a worker process which retains module implementations.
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

pub const ABI: u64 = 5;
type Channel = Rc<RefCell<Transport>>;
// A C boundary retains a tail-calling Lua frame while reading its source.
// No source positions, block identity or local values enter this fact.
fn file_fact(lua:&Lua,callback:Function,top_level:bool,namespace_address:bool)->mlua::Result<Function> {
            lua.create_function(move |lua, mut arguments:MultiValue| {
                let mut caller=None;
                for level in 0..64 {
                    let Some((what,source))=lua.inspect_stack(level,|frame| {
                        let source=frame.source();(source.what,source.source.map(|source|source.into_owned()))
                    }) else {break};
                    let Some(source)=source else {continue};
                    let path=source.trim_start_matches('@').replace('\\',"/");
                    if what=="C" || path.contains("/lua/typeql/") || path.starts_with("lua/typeql/") || path.contains("/share/lua/") && path.contains("/typeql/") {continue;}
                    caller=Some((what,path));break;
                }
                let Some((what,path))=caller else {return Err(mlua::Error::runtime("missing access file"));};
                if top_level && what!="main" {return Err(mlua::Error::runtime("tq.use must be called at file top level"));}
                let address = if !namespace_address { path } else {
                    let cwd = std::env::current_dir().map_err(mlua::Error::external)?;
                    let absolute = |path: &Path| crate::platform::normalized(&if path.is_absolute() {path.to_path_buf()} else {cwd.join(path)});
                    let path = absolute(Path::new(&path));
                    let root = absolute(Path::new(&std::env::var("TYPEQL_ROOT").unwrap_or_else(|_| ".".into())));
                    typeql_core::file_namespace_name(&path, &root)
                };
                arguments.push_front(LuaValue::String(lua.create_string(address)?));
                callback.call::<MultiValue>(arguments)
            })
}
struct CommandGuard(Rc<Cell<bool>>);
impl Drop for CommandGuard {
    fn drop(&mut self) {
        self.0.set(false);
    }
}
struct ConstructionScope {
    active: Rc<Cell<bool>>,
    previous: bool,
}
impl ConstructionScope {
    fn enter(active: &Rc<Cell<bool>>) -> Self {
        Self {
            previous: active.replace(true),
            active: active.clone(),
        }
    }
}
impl Drop for ConstructionScope {
    fn drop(&mut self) {
        self.active.set(self.previous)
    }
}
fn external(error: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::runtime(error.to_string())
}
fn observe_file(channel: &Channel, method: &str, path: &mlua::String) -> mlua::Result<()> {
    let path = std::path::absolute(Path::new(path.to_str()?.as_ref())).map_err(external)?;
    channel.borrow_mut().exchange(json!({
        "operation": "storage",
        "method": method,
        "path": crate::platform::normalized(&path),
    })).map_err(external)?;
    Ok(())
}

fn observe_code_inputs(
    lua: &Lua,
    module: &Table,
    channel: &Channel,
) -> mlua::Result<()> {
    let executing = Rc::new(Cell::new(false));
    let code_scope = executing.clone();
    module.set("execute_code", lua.create_function(move |_, mut args: MultiValue| {
        let Some(LuaValue::Function(body)) = args.pop_front() else {
            return Err(external("expected a Lua function"));
        };
        let _scope = ConstructionScope::enter(&code_scope);
        body.call::<MultiValue>(args)
    })?)?;

    let globals = lua.globals();
    let os: Table = globals.get("os")?;
    let getenv: Function = os.get("getenv")?;
    let scope = executing.clone();
    let transport = channel.clone();
    module.set("code_getenv", lua.create_function(move |_, name: mlua::String| {
        let value: Option<mlua::String> = getenv.call(name.clone())?;
        if scope.get() {
            use sha2::{Digest, Sha256};
            let digest = value.as_ref().map(|value| format!("{:x}", Sha256::digest(value.as_bytes())));
            transport.borrow_mut().exchange(json!({
                "operation": "storage", "method": "environment", "name": name.to_str()?.as_ref(), "hash": digest
            })).map_err(external)?;
        }
        Ok(value)
    })?)?;

    let io: Table = globals.get("io")?;
    let raw_open: Function = io.get("open")?;
    module.set("source_open", raw_open)?;
    for (table, name, method) in [
        (&io, "open", "file_bytes"),
        (&io, "lines", "file_bytes"),
        (&globals, "loadfile", "lua_code_file"),
        (&globals, "dofile", "lua_code_file"),
    ] {
        let reader: Function = table.get(name)?;
        let scope = executing.clone();
        let transport = channel.clone();
        module.set(format!("code_{name}"), lua.create_function(move |_, args: MultiValue| {
            if scope.get() {
                if let Some(LuaValue::String(path)) = args.front() {
                    let reads = name != "open" || match args.get(1) {
                        None | Some(LuaValue::Nil) => true,
                        Some(LuaValue::String(mode)) => mode.as_bytes().starts_with(b"r"),
                        _ => false,
                    };
                    if reads { observe_file(&transport, method, path)?; }
                }
            }
            reader.call::<MultiValue>(args)
        })?)?;
    }
    Ok(())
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
// Match the SDK JSON contract before any data crosses the process boundary.
fn from_lua(_lua: &Lua, value: LuaValue) -> mlua::Result<Value> {
    fn visit(
        value: LuaValue,
        depth: usize,
        active: &mut std::collections::HashSet<usize>,
    ) -> mlua::Result<Value> {
        if depth > 128 {
            return Err(external("Lua transport value exceeds 128 levels"));
        }
        Ok(match value {
            LuaValue::Nil => Value::Null,
            LuaValue::Boolean(v) => Value::Bool(v),
            LuaValue::Integer(v) => v.into(),
            LuaValue::Number(v) => serde_json::Number::from_f64(v)
                .map(Value::Number)
                .ok_or_else(|| external("nonfinite numbers must be represented explicitly"))?,
            LuaValue::String(v) => Value::String(v.to_str()?.to_string()),
            LuaValue::Table(table) => {
                let kind = table
                    .metatable()
                    .map(|mt| mt.raw_get::<Option<String>>("__typeql_json_kind"))
                    .transpose()?
                    .flatten();
                if kind.as_deref() == Some("null") {
                    return Ok(Value::Null);
                }
                let pointer = table.to_pointer() as usize;
                if !active.insert(pointer) {
                    return Err(external("cyclic Lua transport value"));
                }
                let pairs = table
                    .pairs::<LuaValue, LuaValue>()
                    .collect::<mlua::Result<Vec<_>>>()?;
                let array = kind.as_deref() == Some("array")
                    || kind.is_none()
                        && pairs.iter().any(|(k, _)| matches!(k, LuaValue::Integer(_)));
                let result = if array {
                    let mut values = vec![Value::Null; pairs.len()];
                    for (key, value) in pairs {
                        let LuaValue::Integer(index) = key else {
                            return Err(external("mixed Lua table keys"));
                        };
                        if index < 1 || index as usize > values.len() {
                            return Err(external("sparse Lua array"));
                        }
                        values[index as usize - 1] = visit(value, depth + 1, active)?;
                    }
                    Value::Array(values)
                } else {
                    let mut object = serde_json::Map::new();
                    for (key, value) in pairs {
                        let LuaValue::String(key) = key else {
                            return Err(external("JSON object keys must be strings"));
                        };
                        object.insert(key.to_str()?.to_string(), visit(value, depth + 1, active)?);
                    }
                    Value::Object(object)
                };
                active.remove(&pointer);
                result
            }
            _ => return Err(external("unsupported Lua transport value")),
        })
    }
    visit(value, 0, &mut Default::default())
}
fn to_lua(lua: &Lua, value: &Value) -> mlua::Result<LuaValue> {
    Ok(match value {
        Value::Null => LuaValue::Table(lua.named_registry_value("typeql.null")?),
        Value::Array(values) => {
            let table = lua.create_table_with_capacity(values.len(), 0)?;
            table.set_metatable(Some(lua.array_metatable()))?;
            for (i, value) in values.iter().enumerate() {
                table.raw_set(i + 1, to_lua(lua, value)?)?;
            }
            LuaValue::Table(table)
        }
        Value::Object(values) => {
            let table = lua.create_table_with_capacity(0, values.len())?;
            for (key, value) in values {
                table.raw_set(key.as_str(), to_lua(lua, value)?)?;
            }
            LuaValue::Table(table)
        }
        _ => lua.to_value(value)?,
    })
}
fn install_json_values(lua: &Lua, module: &Table) -> mlua::Result<()> {
    let array = lua.array_metatable();
    array.raw_set("__metatable", LuaValue::Nil)?;
    array.raw_set("__typeql_json_kind", "array")?;
    module.set("array_metatable", array)?;
    let null = lua.create_table()?;
    let null_mt = lua.create_table()?;
    null_mt.raw_set("__typeql_json_kind", "null")?;
    null.set_metatable(Some(null_mt))?;
    lua.set_named_registry_value("typeql.null", null.clone())?;
    module.set("null", null)?;
    Ok(())
}

fn module_paths(library: &str, root: &str) -> [String; 7] {
    [
        format!("{library}/lua/?.lua"),
        format!("{library}/lua/?/init.lua"),
        format!("{root}/lua/?.lua"),
        format!("{root}/lua/?/init.lua"),
        format!("{root}/?.lua"),
        format!("{root}/?/init.lua"),
        format!("{library}/?.lua"),
    ]
}

/// Fixture manifests are input data. Read them in a fresh Lua invocation
/// without a model or a construction host, independent of any saved-model owner.
pub(crate) fn read_fixture_manifest(
    workspace: &crate::workspace::Workspace,
    name: &str,
) -> mlua::Result<Value> {
    let lua = Lua::new_with(
        StdLib::PACKAGE | StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8,
        LuaOptions::default(),
    )?;
    let package: Table = lua.globals().get("package")?;
    let library = crate::platform::normalized(&workspace.library);
    let root = crate::platform::normalized(&workspace.root);
    package.set("path", module_paths(&library, &root).join(";"))?;
    let host = lua.create_table()?;
    install_json_values(&lua, &host)?;
    let loaded: Table = package.get("loaded")?;
    loaded.set("typeql._host", host)?;
    let value = lua.load("return require(...)").call::<LuaValue>(name)?;
    from_lua(&lua, value)
}

pub struct Vm {
    lua: Lua,
    transport: Channel,
    exhausted: Rc<Cell<bool>>,
}
impl Vm {
    fn new(transport: Channel, redirect: bool) -> mlua::Result<Self> {
        // SDK declarations report executing source files and diagnostic locations.
        let lua = unsafe { Lua::unsafe_new_with(StdLib::ALL, LuaOptions::default()) };
        if let Ok(source) = std::env::var("TYPEQL_INPUT_PROVIDER") {
            let source: Value = serde_json::from_str(&source).map_err(external)?;
            let os: Table = lua.globals().get("os")?;
            os.set(
                "getenv",
                lua.create_function(move |_, name: String| {
                    if matches!(
                        name.as_str(),
                        "TYPEQL_LSP_RESTRICT"
                            | "TYPEQL_EXPLORER_TOKEN"
                            | "TYPEQL_EXPLORER_URL"
                            | "TYPEQL_ROOT"
                            | "TYPEQL_LIBRARY_ROOT"
                            | "TYPEQL_STORE_FILE"
                            | "TYPEQL_PROJECT_MODULE"
                            | "TYPEQL_LSP_BIN"
                            | "PWD"
                    ) {
                        return Ok(std::env::var(name).ok());
                    }
                    crate::input_provider::value(Some(&source), &name).map_err(external)
                })?,
            )?;
        }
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
            let caught = exhausted.clone();
            let mark = lua.create_function(move |_, value: LuaValue| {
                if memory_value(&value) {
                    caught.set(true);
                }
                Ok(())
            })?;
            // Keep native xpcall's error-handler stack and Lua's yieldable calls.
            lua.load(r#"local mark=...;local p,x=pcall,xpcall
pcall=function(...) local r=table.pack(p(...));if not r[1] then mark(r[2]) end;return table.unpack(r,1,r.n) end
xpcall=function(fn,handler,...) return x(fn,function(err) mark(err);return handler(err) end,...) end"#).call::<()>(mark)?;
        }
        let module = lua.create_table()?;
        module.set("abi", ABI)?;
        observe_code_inputs(&lua, &module, &transport)?;
        module.set("file_use",lua.create_function(|lua,callback:Function|file_fact(lua,callback,true,false))?)?;
        module.set("file_context",lua.create_function(|lua,callback:Function|file_fact(lua,callback,false,true))?)?;
        module.set("file_access",lua.create_function(|lua,callback:Function|file_fact(lua,callback,false,false))?)?;
        let construction = Rc::new(Cell::new(false));
        let building = construction.clone();
        module.set("require_inspection", lua.create_function(move |_, ()| {
            if building.get() {
                return Err(mlua::Error::runtime("computed types are available only when inspecting a built model"));
            }
            Ok(())
        })?)?;
        let building = construction.clone();
        module.set(
            "model_factory",
            lua.create_function(move |_, factory: Function| {
                let _construction = ConstructionScope::enter(&building);
                factory.call::<MultiValue>(())
            })?,
        )?;
        let building = construction.clone();
        module.set(
            "construction_scope",
            lua.create_function(move |_, body: Function| {
                let _construction = ConstructionScope::enter(&building);
                body.call::<MultiValue>(())
            })?,
        )?;
        install_json_values(&lua, &module)?;
        let channel = transport.clone();
        module.set(
            "reference_generation",
            lua.create_function(move |_, ()| Ok(channel.borrow().binding_generation))?,
        )?;
        let channel = transport.clone();
        module.set(
            "same_store",
            lua.create_function(move |_, id: u64| {
                let store = if (1 << 60..1 << 61).contains(&id) {
                    ((id - (1 << 60)) >> 44) as u16
                } else {
                    0
                };
                Ok(store == channel.borrow().project_store)
            })?,
        )?;
        let channel = transport.clone();
        module.set(
            "transmissions",
            lua.create_function(move |lua, weak: Option<String>| {
                // Wire inventories belong to a physical engine, not to a Lua VM.
                // The store address is runtime metadata and never part of cell IDs.
                let buckets = Rc::new(RefCell::new(None::<((u64, u16), Table)>));
                let table = lua.create_table()?;
                let mt = lua.create_table()?;
                let read = buckets.clone();
                let input = channel.clone();
                mt.set(
                    "__index",
                    lua.create_function(move |_, (_, key): (Table, LuaValue)| {
                        match read.borrow().as_ref() {
                            Some((tag, bucket)) if *tag == input.borrow().inventory() => {
                                bucket.raw_get::<LuaValue>(key)
                            }
                            _ => Ok(LuaValue::Nil),
                        }
                    })?,
                )?;
                let output = channel.clone();
                mt.set(
                    "__newindex",
                    lua.create_function(
                        move |lua, (_, key, value): (Table, LuaValue, LuaValue)| {
                            let store = output.borrow().inventory();
                            let mut buckets = buckets.borrow_mut();
                            if buckets.as_ref().is_none_or(|(tag, _)| *tag != store) {
                                let table = lua.create_table()?;
                                if let Some(mode) = &weak {
                                    let mt = lua.create_table()?;
                                    mt.set("__mode", mode.as_str())?;
                                    table.set_metatable(Some(mt))?;
                                }
                                *buckets = Some((store, table));
                            }
                            buckets.as_ref().unwrap().1.raw_set(key, value)
                        },
                    )?,
                )?;
                table.set_metatable(Some(mt))?;
                Ok(table)
            })?,
        )?;
        let channel = transport.clone();
        module.set(
            "node_reference",
            lua.create_function(move |_, ()| Ok(channel.borrow_mut().node_reference()))?,
        )?;
        let channel = transport.clone();
        module.set(
            "emit",
            lua.create_function(move |lua, input: LuaValue| {
                let request = from_lua(lua, input)?;
                if !(request["operation"] == "transport"
                    && matches!(
                        request["method"].as_str(),
                        Some(
                            "module_executing"
                                | "module_finished"
                                | "factory_executing"
                                | "factory_finished"
                        )
                    ))
                    && request["operation"] != "module_graph"
                {
                    return failure(
                        lua,
                        CoreError::Invalid(
                            "only graph publications support notifications"
                                .into(),
                        ),
                    );
                }
                let mut channel = channel.borrow_mut();
                match channel
                    .notify(request)
                    .and_then(|_| channel.flush_notifications())
                {
                    Ok(()) => Ok(MultiValue::from_vec(vec![LuaValue::Boolean(true)])),
                    Err(error) => failure(lua, error),
                }
            })?,
        )?;
        let channel = transport.clone();
        module.set(
            "transport_totals",
            lua.create_function(move |lua, ()| {
                to_lua(
                    lua,
                    &serde_json::to_value(&channel.borrow().totals)
                        .map_err(mlua::Error::external)?,
                )
            })?,
        )?;
        let channel = transport.clone();
        let heap = exhausted.clone();
        let building = construction;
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
                match channel.borrow_mut().request(request, building.get()) {
                    Ok(value) => Ok(MultiValue::from_vec(vec![to_lua(lua, &value)?])),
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
                    .begin_command()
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
        module.set("scope_index",lua.create_function(|lua,(path,bindings,source):(String,bool,Option<String>)| {
            let source=match source { Some(source)=>source,None=>std::fs::read_to_string(path).map_err(external)? };
            let value=if bindings {json!({"scopes":crate::syntax::lexical_scopes(&source).map_err(external)?,"offsets":crate::syntax::probe_offsets(&source).map_err(external)?,"module_offsets":crate::syntax::module_probe_offsets(&source).map_err(external)?,"functions":crate::syntax::callable_bindings(&source).map_err(external)?})}else{serde_json::to_value(crate::syntax::lexical_scopes(&source).map_err(external)?).map_err(external)?};
            to_lua(lua,&value)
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
        lua.load("package.searchers[3]=function(name) for _,ext in ipairs{'.so','.dll','.dylib'} do local file=package.searchpath(name,(package.path:gsub('%.lua',ext)));if file then error('TypeQL: C modules are not supported: '..name,0) end end;return '' end;package.searchers[4]=nil").exec()?;
        let library = std::env::var("TYPEQL_LIBRARY_ROOT")
            .map_err(external)?
            .replace('\\', "/");
        let root = std::env::var("TYPEQL_ROOT")
            .map_err(external)?
            .replace('\\', "/");
        let mut paths = module_paths(&library, &root).to_vec();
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
        let before = self.transport.borrow().totals.clone();
        if let Some(engine) = message["engine"].as_u64() {
            self.transport
                .borrow_mut()
                .bind(engine, message["reset_binding"] == true);
        }
        let result = (|| -> mlua::Result<Value> {
            let evaluate: Function = self
                .lua
                .load("return require('typeql.runtime.lsp_request').evaluate")
                .eval()?;
            let value: LuaValue = evaluate.call(to_lua(&self.lua, &message)?)?;
            if self.exhausted.get() {
                return Err(external("Lua heap limit exceeded"));
            }
            from_lua(&self.lua, value)
        })();
        let mut response=result.unwrap_or_else(|e|json!({"ok":false,"error":e.to_string(),"code":if self.exhausted.get() || matches!(e,mlua::Error::MemoryError(_)){"resource-limit"}else{"invalid-request"}}));
        response["transport"] =
            serde_json::to_value(self.transport.borrow().totals.since(&before)).unwrap();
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
        let script = arguments.get(1).ok_or("usage: typeql --run SCRIPT [ARGS]")?;
        let script = std::path::absolute(script).map_err(|e|e.to_string())?;
        // Invocation context comes from Rust's explicit entrypoint, never from
        // a failing expression's source location or Lua debug inspection.
        channel.borrow_mut().script_context(crate::platform::normalized(&script));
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
            .load("return require('typeql.runtime.cli_request').new()")
            .eval()
            .map_err(|e| e.to_string())?;
        while let Some(message) = protocol::read_message(&mut input)? {
            let response = evaluate
                .call::<LuaValue>(to_lua(&vm.lua, &message).map_err(|e| e.to_string())?)
                .and_then(|v| from_lua(&vm.lua, v));
            protocol::write_message(
                &mut output,
                &response.unwrap_or_else(|e| json!({"error":e.to_string()})),
            )?;
        }
    } else {
        while let Some(message) = protocol::read_message(&mut input)? {
            protocol::write_message(&mut output, &vm.evaluate(message))?;
        }
    }
    Ok(0)
}

#[cfg(test)]
mod fixture_manifest_tests {
    use super::*;

    #[test]
    fn fixture_manifest_reads_current_saved_seed_modules() {
        let root = std::env::temp_dir().join(format!("typeql-seeds-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let workspace = crate::workspace::Workspace {
            library: Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().into(),
            root: root.clone(),
            entrypoint: "project".into(),
        };
        std::fs::write(root.join("manifest.lua"), "return require('rows')").unwrap();
        let rows = root.join("rows.lua");
        for label in ["first", "revised"] {
            std::fs::write(
                &rows,
                format!("local json=require('typeql.json'); return {{'{label}',false,0,json.null}}"),
            ).unwrap();
            assert_eq!(
                read_fixture_manifest(&workspace, "manifest").unwrap(),
                json!([label, false, 0, null]),
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
