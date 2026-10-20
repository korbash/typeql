//! Lua transport. The core receives serde values; callbacks and environments
//! stay in the adapter. Native calls use the direct table transport.
use serde_json::{Map, Number, Value};
use std::collections::HashSet;
use std::ffi::{c_char, c_int, c_void};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;

type LuaState = c_void;
type Owner = Option<Rc<crate::context::CoreContext>>;
unsafe fn owner(state: *mut LuaState) -> Result<Rc<crate::context::CoreContext>, String> {
    (&*lua_touserdata(state, -1001001).cast::<Owner>())
        .as_ref()
        .cloned()
        .ok_or("TypeQL core context has been released".into())
}
extern "C" {
    fn luaL_newstate() -> *mut LuaState;
    fn luaL_openlibs(state: *mut LuaState);
    fn lua_close(state: *mut LuaState);
    fn luaL_loadbufferx(
        state: *mut LuaState,
        source: *const c_char,
        len: usize,
        name: *const c_char,
        mode: *const c_char,
    ) -> c_int;
    fn lua_pcallk(
        state: *mut LuaState,
        args: c_int,
        results: c_int,
        error: c_int,
        context: isize,
        continuation: *const c_void,
    ) -> c_int;
    fn lua_newuserdatauv(state: *mut LuaState, size: usize, values: c_int) -> *mut c_void;
    fn lua_touserdata(state: *mut LuaState, index: c_int) -> *mut c_void;
    fn lua_tolstring(state: *mut LuaState, index: c_int, len: *mut usize) -> *const c_char;
    fn lua_pushlstring(state: *mut LuaState, text: *const c_char, len: usize) -> *const c_char;
    fn lua_pushnil(state: *mut LuaState);
    fn lua_createtable(state: *mut LuaState, array: c_int, records: c_int);
    fn lua_pushcclosure(
        state: *mut LuaState,
        function: unsafe extern "C" fn(*mut LuaState) -> c_int,
        upvalues: c_int,
    );
    fn lua_setfield(state: *mut LuaState, index: c_int, name: *const c_char);
    fn lua_rawget(state: *mut LuaState, index: c_int) -> c_int;
    fn lua_type(state: *mut LuaState, index: c_int) -> c_int;
    fn lua_gettop(state: *mut LuaState) -> c_int;
    fn lua_checkstack(state: *mut LuaState, extra: c_int) -> c_int;
    fn lua_settop(state: *mut LuaState, index: c_int);
    fn lua_topointer(state: *mut LuaState, index: c_int) -> *const c_void;
    fn lua_toboolean(state: *mut LuaState, index: c_int) -> c_int;
    fn lua_isinteger(state: *mut LuaState, index: c_int) -> c_int;
    fn lua_tointegerx(state: *mut LuaState, index: c_int, valid: *mut c_int) -> i64;
    fn lua_tonumberx(state: *mut LuaState, index: c_int, valid: *mut c_int) -> f64;
    fn lua_getmetatable(state: *mut LuaState, index: c_int) -> c_int;
    fn lua_setmetatable(state: *mut LuaState, index: c_int) -> c_int;
    fn lua_next(state: *mut LuaState, index: c_int) -> c_int;
    fn lua_rawlen(state: *mut LuaState, index: c_int) -> usize;
    fn lua_rawgeti(state: *mut LuaState, index: c_int, key: i64) -> c_int;
    fn lua_rawseti(state: *mut LuaState, index: c_int, key: i64);
    fn lua_settable(state: *mut LuaState, index: c_int);
    fn lua_pushvalue(state: *mut LuaState, index: c_int);
    fn lua_pushboolean(state: *mut LuaState, value: c_int);
    fn lua_pushinteger(state: *mut LuaState, value: i64);
    fn lua_pushnumber(state: *mut LuaState, value: f64);
}

unsafe fn push(state: *mut LuaState, text: &str) {
    lua_pushlstring(state, text.as_ptr().cast(), text.len());
}

unsafe fn string(state: *mut LuaState, index: c_int) -> Result<String, String> {
    let mut len = 0;
    let pointer = lua_tolstring(state, index, &mut len);
    if pointer.is_null() {
        return Err("data field must be a string".into());
    }
    let bytes = std::slice::from_raw_parts(pointer.cast::<u8>(), len);
    String::from_utf8(bytes.to_vec()).map_err(|_| "TypeQL strings must be UTF-8".into())
}
unsafe fn read(
    state: *mut LuaState,
    index: c_int,
    null: *const c_void,
    seen: &mut HashSet<*const c_void>,
) -> Result<Value, String> {
    if lua_checkstack(state, 8) == 0 {
        return Err("TypeQL input exceeds the Lua stack limit".into());
    }
    let index = if index < 0 {
        lua_gettop(state) + index + 1
    } else {
        index
    };
    if lua_topointer(state, index) == null && !null.is_null() {
        return Ok(Value::Null);
    }
    match lua_type(state, index) {
        0 => Ok(Value::Null),
        1 => Ok(Value::Bool(lua_toboolean(state, index) != 0)),
        3 => {
            if lua_isinteger(state, index) != 0 {
                Ok(json_number(lua_tointegerx(
                    state,
                    index,
                    std::ptr::null_mut(),
                )))
            } else {
                Number::from_f64(lua_tonumberx(state, index, std::ptr::null_mut()))
                    .map(Value::Number)
                    .ok_or_else(|| {
                        "nonfinite numbers must be represented explicitly in TypeQL data".into()
                    })
            }
        }
        4 => string(state, index).map(Value::String),
        5 => {
            let pointer = lua_topointer(state, index);
            if !seen.insert(pointer) {
                return Err("cyclic Lua table in TypeQL data".into());
            }
            let top = lua_gettop(state);
            let mut kind = String::new();
            if lua_getmetatable(state, index) != 0 {
                push(state, "__typeql_json_kind");
                lua_rawget(state, -2);
                if lua_type(state, -1) == 4 {
                    kind = string(state, -1)?;
                }
                lua_settop(state, top);
            }
            let length = lua_rawlen(state, index);
            if kind.is_empty() {
                let mut count = 0;
                let mut array = length > 0;
                lua_pushnil(state);
                while lua_next(state, index) != 0 {
                    count += 1;
                    array &= lua_isinteger(state, -2) != 0
                        && (1..=length as i64).contains(&lua_tointegerx(
                            state,
                            -2,
                            std::ptr::null_mut(),
                        ));
                    lua_settop(state, -2);
                }
                if array && count == length {
                    kind = "array".into();
                }
            }
            let value = if kind == "array" {
                let mut values = Vec::with_capacity(length);
                for key in 1..=length {
                    lua_rawgeti(state, index, key as i64);
                    values.push(read(state, -1, null, seen)?);
                    lua_settop(state, -2);
                }
                Value::Array(values)
            } else {
                let mut values = Map::new();
                lua_pushnil(state);
                while lua_next(state, index) != 0 {
                    if lua_type(state, -2) != 4 {
                        return Err("TypeQL object keys must be strings".into());
                    }
                    let key = string(state, -2)?;
                    let value = read(state, -1, null, seen)?;
                    values.insert(key, value);
                    lua_settop(state, -2);
                }
                Value::Object(values)
            };
            seen.remove(&pointer);
            Ok(value)
        }
        _ => Err(
            "TypeQL core accepts data only; Lua closures and runtime handles belong in the adapter"
                .into(),
        ),
    }
}
fn json_number(value: i64) -> Value {
    Value::Number(value.into())
}
unsafe fn output(state: *mut LuaState, value: &Value) -> Result<(), String> {
    if lua_checkstack(state, 8) == 0 {
        return Err("TypeQL output exceeds the Lua stack limit".into());
    }
    match value {
        Value::Null => lua_pushvalue(state, 2),
        Value::Bool(value) => lua_pushboolean(state, *value as c_int),
        Value::Number(value) => {
            if let Some(value) = value.as_i64() {
                lua_pushinteger(state, value);
            } else if let Some(value) = value.as_f64() {
                lua_pushnumber(state, value);
            } else {
                lua_pushnil(state);
            }
        }
        Value::String(value) => push(state, value),
        Value::Array(values) => {
            lua_createtable(state, values.len() as c_int, 0);
            if lua_getmetatable(state, 3) != 0 {
                lua_setmetatable(state, -2);
            }
            for (index, value) in values.iter().enumerate() {
                output(state, value)?;
                lua_rawseti(state, -2, index as i64 + 1);
            }
        }
        Value::Object(values) => {
            lua_createtable(state, 0, values.len() as c_int);
            if lua_getmetatable(state, 4) != 0 {
                lua_setmetatable(state, -2);
            }
            for (key, value) in values {
                push(state, key);
                output(state, value)?;
                lua_settable(state, -3);
            }
        }
    }
    Ok(())
}
unsafe extern "C" fn request_data(state: *mut LuaState) -> c_int {
    let context = match owner(state) {
        Ok(c) => c,
        Err(e) => {
            lua_pushnil(state);
            push(state, &e);
            return 2;
        }
    };
    let _allocations = crate::allocations::Meter::new(&context.stats);
    let timed = context.stats.enabled.get();
    let begin = if timed {
        crate::diagnostics::cpu_ns()
    } else {
        0
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        let input = read(state, 1, lua_topointer(state, 2), &mut HashSet::new())?;
        if timed {
            let key = format!(
                "{}:{}",
                input["operation"].as_str().unwrap_or(""),
                input["method"].as_str().unwrap_or("")
            );
            *context.stats.requests.borrow_mut().entry(key).or_default() += 1;
        }
        let ready = if timed {
            crate::diagnostics::cpu_ns()
        } else {
            0
        };
        if timed {
            crate::diagnostics::add(&context.stats.read_ns, ready - begin)
        }
        let result = crate::context::enter(Rc::clone(&context), || crate::dispatch(input));
        if timed {
            crate::diagnostics::add(
                &context.stats.dispatch_ns,
                crate::diagnostics::cpu_ns() - ready,
            )
        }
        result
    }))
    .unwrap_or_else(|failure| {
        Err(failure
            .downcast_ref::<String>()
            .cloned()
            .unwrap_or_else(|| "TypeQL core encountered an internal error".into()))
    });
    let begin = if timed {
        crate::diagnostics::cpu_ns()
    } else {
        0
    };
    let count = match result {
        Ok(value) => {
            let top = lua_gettop(state);
            match output(state, &value) {
                Ok(()) => 1,
                Err(error) => {
                    lua_settop(state, top);
                    lua_pushnil(state);
                    push(state, &error);
                    2
                }
            }
        }
        Err(error) => {
            lua_pushnil(state);
            push(state, &error);
            2
        }
    };
    if timed {
        crate::diagnostics::add(
            &context.stats.write_ns,
            crate::diagnostics::cpu_ns() - begin,
        )
    }
    count
}

unsafe extern "C" fn release_context(state: *mut LuaState) -> c_int {
    (&mut *lua_touserdata(state, 1).cast::<Owner>()).take();
    0
}
// Argument vectors preserve spaces, quotes and non-ASCII filenames on every
// platform. This is transport IO, separate from semantic request dispatch.
unsafe extern "C" fn scope_index(state: *mut LuaState) -> c_int {
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<String, String> {
        let binary = string(state, 1)?;
        let path = string(state, 2)?;
        let output = std::process::Command::new(binary)
            .args([
                if lua_toboolean(state, 3) != 0 {
                    "--binding-index"
                } else {
                    "--scope-index"
                },
                &path,
            ])
            .output()
            .map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err(format!(
                "syntax helper failed ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        String::from_utf8(output.stdout).map_err(|e| e.to_string())
    }))
    .unwrap_or_else(|_| Err("syntax helper transport failed".into()));
    match result {
        Ok(value) => {
            push(state, &value);
            1
        }
        Err(error) => {
            lua_pushnil(state);
            push(state, &error);
            2
        }
    }
}
unsafe extern "C" fn run_process(state: *mut LuaState) -> c_int {
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<String, String> {
        use std::{
            io::Write,
            process::{Command, Stdio},
        };
        let binary = string(state, 1)?;
        let args: Vec<String> =
            serde_json::from_str(&string(state, 2)?).map_err(|e| e.to_string())?;
        let input = string(state, 3)?;
        let mut child = Command::new(binary)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut stdin = child.stdin.take().unwrap();
        let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
        let output = child.wait_with_output().map_err(|e| e.to_string())?;
        writer
            .join()
            .map_err(|_| "process input writer panicked")?
            .map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err(format!(
                "helper failed ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        String::from_utf8(output.stdout).map_err(|e| e.to_string())
    }))
    .unwrap_or_else(|_| Err("process transport failed".into()));
    match result {
        Ok(value) => {
            push(state, &value);
            1
        }
        Err(error) => {
            lua_pushnil(state);
            push(state, &error);
            2
        }
    }
}
unsafe extern "C" fn binary_stdio(state: *mut LuaState) -> c_int {
    // Only the worker protocol requests this: Windows text streams translate
    // CRLF and stop at Ctrl-Z, which corrupts byte-counted LSP messages.
    #[cfg(windows)]
    {
        extern "C" {
            fn _setmode(fd: c_int, mode: c_int) -> c_int;
        }
        if _setmode(0, 0x8000) == -1 || _setmode(1, 0x8000) == -1 {
            lua_pushnil(state);
            push(state, "cannot switch worker stdio to binary mode");
            return 2;
        }
    }
    lua_pushboolean(state, 1);
    1
}
// One fresh Lua VM per request, sharing only the disk store with the stable
// transport owner. Closing the VM releases every facade, closure and scope.
unsafe extern "C" fn isolated_request(state: *mut LuaState) -> c_int {
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<String, String> {
        let context = owner(state)?;
        let message = string(state, 1)?;
        let path = string(state, 2)?;
        let cpath = string(state, 3)?;
        context.store.reset_request();
        crate::context::isolated(Rc::clone(&context.store), || {
            let child = luaL_newstate();
            if child.is_null() {
                return Err("cannot create request Lua VM".into());
            }
            struct Vm(*mut LuaState);
            impl Drop for Vm {
                fn drop(&mut self) {
                    unsafe { lua_close(self.0) }
                }
            }
            let _vm = Vm(child);
            luaL_openlibs(child);
            let source=b"local message,path,cpath=...;package.path=path;package.cpath=cpath;io.stdout=io.stderr;io.output(io.stderr);print=function(...) local out={};for i=1,select('#',...) do out[i]=tostring(select(i,...)) end;io.stderr:write(table.concat(out,'\\t'),'\\n') end;local J=require('typeql.json');return J.encode(require('typeql.runtime.lsp_request').evaluate(J.decode(message)))";
            if luaL_loadbufferx(
                child,
                source.as_ptr().cast(),
                source.len(),
                b"@typeql-request\0".as_ptr().cast(),
                b"t\0".as_ptr().cast(),
            ) != 0
            {
                return Err(string(child, -1)?);
            }
            push(child, &message);
            push(child, &path);
            push(child, &cpath);
            if lua_pcallk(child, 3, 1, 0, 0, std::ptr::null()) != 0 {
                return Err(string(child, -1)?);
            }
            string(child, -1)
        })
    }));
    match result {
        Ok(Ok(value)) => {
            push(state, &value);
            1
        }
        Ok(Err(error)) => {
            lua_pushnil(state);
            push(state, &error);
            2
        }
        Err(_) => {
            lua_pushnil(state);
            push(state, "request VM panicked");
            2
        }
    }
}
#[no_mangle]
pub unsafe extern "C" fn luaopen_typeql_core(state: *mut LuaState) -> c_int {
    let context = match crate::context::CoreContext::configured() {
        Ok(context) => context,
        Err(failure) => {
            lua_pushnil(state);
            push(state, &failure);
            return 2;
        }
    };
    lua_createtable(state, 0, 4);
    lua_pushcclosure(state, run_process, 0);
    lua_setfield(state, -2, b"run_process\0".as_ptr().cast());
    lua_pushcclosure(state, scope_index, 0);
    lua_setfield(state, -2, b"scope_index\0".as_ptr().cast());
    lua_pushcclosure(state, binary_stdio, 0);
    lua_setfield(state, -2, b"binary_stdio\0".as_ptr().cast());
    let owner = lua_newuserdatauv(state, std::mem::size_of::<Owner>(), 0);
    owner.cast::<Owner>().write(Some(Rc::new(context)));
    lua_createtable(state, 0, 1);
    lua_pushcclosure(state, release_context, 0);
    lua_setfield(state, -2, b"__gc\0".as_ptr().cast());
    lua_setmetatable(state, -2);
    lua_pushvalue(state, -1);
    lua_pushcclosure(state, isolated_request, 1);
    lua_setfield(state, -3, b"isolated_request\0".as_ptr().cast());
    lua_pushcclosure(state, request_data, 1);
    lua_setfield(state, -2, b"request_data\0".as_ptr().cast());
    1
}
