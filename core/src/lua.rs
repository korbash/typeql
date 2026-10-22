//! Lua transport. The core receives serde values; callbacks and environments
//! stay in the adapter. Native calls use the direct table transport.
use serde_json::{Map, Number, Value};
use std::collections::HashSet;
use std::ffi::{c_char, c_int, c_void};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;

type LuaState = c_void;
#[repr(C)]
#[derive(Default)]
struct Memory {
    used: usize,
    limit: usize,
    exhausted: c_int,
}
type Owner = Option<Rc<crate::context::CoreContext>>;
unsafe fn owner(state: *mut LuaState) -> Result<Rc<crate::context::CoreContext>, crate::CoreError> {
    let slot = typeql_owner(state).cast::<*mut Owner>();
    if slot.is_null() || (*slot).is_null() {
        return Err("TypeQL core context has been released".into());
    }
    (&**slot).as_ref().cloned().ok_or(crate::CoreError::Invalid(
        "TypeQL core context has been released".into(),
    ))
}
extern "C" {
    fn typeql_owner(state: *mut LuaState) -> *mut c_void;
    fn typeql_newstate(memory: *mut Memory) -> *mut LuaState;
    fn typeql_memory_exhausted(state: *mut LuaState) -> c_int;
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
        continuation: Option<unsafe extern "C" fn(*mut LuaState, c_int, isize) -> c_int>,
    ) -> c_int;
    fn lua_touserdata(state: *mut LuaState, index: c_int) -> *mut c_void;
    fn lua_tolstring(state: *mut LuaState, index: c_int, len: *mut usize) -> *const c_char;
    fn lua_pushnil(state: *mut LuaState);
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
    fn lua_next(state: *mut LuaState, index: c_int) -> c_int;
    fn lua_rawlen(state: *mut LuaState, index: c_int) -> usize;
    fn lua_rawgeti(state: *mut LuaState, index: c_int, key: i64) -> c_int;
    fn lua_copy(state: *mut LuaState, from: c_int, to: c_int);
    fn lua_pushvalue(state: *mut LuaState, index: c_int);
    fn lua_pushboolean(state: *mut LuaState, value: c_int);
}

unsafe fn push(state: *mut LuaState, text: &str) -> bool {
    let top = lua_gettop(state);
    let op = OutputOp {
        kind: 5,
        text: text.as_ptr().cast(),
        length: text.len(),
        ..Default::default()
    };
    if typeql_output(state, &op, 1, 0, 0, 0) == 0 {
        true
    } else {
        lua_settop(state, top);
        false
    }
}

unsafe fn string(state: *mut LuaState, index: c_int) -> Result<String, crate::CoreError> {
    if lua_type(state, index) != 4 {
        return Err("data field must be a string".into());
    }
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
) -> Result<Value, crate::CoreError> {
    if seen.len() > 128 {
        return Err("TypeQL input nesting exceeds 128 levels".into());
    }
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
                if !push(state, "__typeql_json_kind") {
                    return Err(crate::CoreError::Limit(
                        "Lua input allocation failed".into(),
                    ));
                }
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
#[derive(Default)]
#[repr(C)]
struct OutputOp {
    kind: c_int,
    integer: i64,
    number: f64,
    text: *const c_char,
    length: usize,
}
#[repr(C)]
struct Module {
    owner: *mut c_void,
    transferred: c_int,
    release_context: unsafe extern "C" fn(*mut LuaState) -> c_int,
    request_data: unsafe extern "C" fn(*mut LuaState) -> c_int,
    command: unsafe extern "C" fn(*mut LuaState) -> c_int,
    isolated_request: unsafe extern "C" fn(*mut LuaState) -> c_int,
    run_process: unsafe extern "C" fn(*mut LuaState) -> c_int,
    scope_index: unsafe extern "C" fn(*mut LuaState) -> c_int,
    binary_stdio: unsafe extern "C" fn(*mut LuaState) -> c_int,
}
extern "C" {
    fn typeql_output(
        state: *mut LuaState,
        ops: *const OutputOp,
        length: usize,
        null_index: c_int,
        array_index: c_int,
        object_index: c_int,
    ) -> c_int;
    fn typeql_module(state: *mut LuaState, module: *mut Module) -> c_int;
    fn typeql_openlibs(state: *mut LuaState) -> c_int;
    fn lua_rotate(state: *mut LuaState, index: c_int, count: c_int);
}
unsafe fn output(state: *mut LuaState, value: &Value) -> Result<(), crate::CoreError> {
    fn encode(
        value: &Value,
        ops: &mut Vec<OutputOp>,
        depth: usize,
    ) -> Result<(), crate::CoreError> {
        if depth > 128 {
            return Err("TypeQL output nesting exceeds 128 levels".into());
        }
        let mut op = OutputOp::default();
        match value {
            Value::Null => op.kind = 1,
            Value::Bool(value) => {
                op.kind = 2;
                op.integer = *value as i64;
            }
            Value::Number(value) => {
                if let Some(value) = value.as_i64() {
                    op.kind = 3;
                    op.integer = value;
                } else if let Some(value) = value.as_f64() {
                    op.kind = 4;
                    op.number = value;
                }
            }
            Value::String(value) => {
                op.kind = 5;
                op.text = value.as_ptr().cast();
                op.length = value.len();
            }
            Value::Array(values) => {
                op.kind = 6;
                op.integer = values.len() as i64;
                ops.push(op);
                for (index, value) in values.iter().enumerate() {
                    encode(value, ops, depth + 1)?;
                    ops.push(OutputOp {
                        kind: 8,
                        integer: index as i64 + 1,
                        ..Default::default()
                    });
                }
                return Ok(());
            }
            Value::Object(values) => {
                op.kind = 7;
                op.integer = values.len() as i64;
                ops.push(op);
                for (key, value) in values {
                    ops.push(OutputOp {
                        kind: 5,
                        text: key.as_ptr().cast(),
                        length: key.len(),
                        ..Default::default()
                    });
                    encode(value, ops, depth + 1)?;
                    ops.push(OutputOp {
                        kind: 9,
                        ..Default::default()
                    });
                }
                return Ok(());
            }
        }
        ops.push(op);
        Ok(())
    }
    let mut ops = Vec::new();
    encode(value, &mut ops, 0)?;
    let top = lua_gettop(state);
    if typeql_output(state, ops.as_ptr(), ops.len(), 2, 3, 4) != 0 {
        return Err(if lua_gettop(state) > top {
            crate::CoreError::Internal(
                string(state, -1).unwrap_or_else(|_| "Lua output allocation failed".into()),
            )
        } else {
            crate::CoreError::Internal("Lua output stack allocation failed".into())
        });
    }
    Ok(())
}
unsafe extern "C" fn request_data(state: *mut LuaState) -> c_int {
    let context = match owner(state) {
        Ok(c) => c,
        Err(e) => {
            lua_pushnil(state);
            if !push(state, &e.to_string()) {
                return 0;
            }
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
    .unwrap_or_else(|failure| Err(crate::error::CoreError::from_panic(failure)));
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
                    context.fail(error.clone());
                    lua_settop(state, top);
                    lua_pushnil(state);
                    if !push(state, &error.to_string()) {
                        return 0;
                    }
                    if !push(state, error.code()) {
                        return 0;
                    }
                    3
                }
            }
        }
        Err(error) => {
            context.fail(error.clone());
            lua_pushnil(state);
            if !push(state, &error.to_string()) {
                return 0;
            }
            if !push(state, error.code()) {
                return 0;
            }
            3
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
    let slot = lua_touserdata(state, 1).cast::<*mut Owner>();
    let owner = std::mem::replace(&mut *slot, std::ptr::null_mut());
    if !owner.is_null() {
        let _ = catch_unwind(AssertUnwindSafe(|| drop(Box::from_raw(owner))));
    }
    0
}
/// Rust owns commit/rollback; Lua supplies one protected callback and arbitrary
/// Lua results stay on its stack. A caught rebind/storage error still poisons
/// this command, so user pcall cannot accidentally publish incomplete state.
unsafe extern "C" fn command(state: *mut LuaState) -> c_int {
    let context = match owner(state) {
        Ok(context) => context,
        Err(error) => {
            lua_pushboolean(state, 0);
            if !push(state, &error.to_string()) {
                return 0;
            }
            return 2;
        }
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        crate::context::enter(
            Rc::clone(&context),
            || -> Result<bool, crate::error::CoreError> {
                context.command("begin")?;
                lua_pushvalue(state, 1);
                let status = lua_pcallk(state, 0, -1, 0, 0, None);
                if status != 0 {
                    context.command("abort")?;
                    return Ok(false);
                }
                if typeql_memory_exhausted(state) != 0 {
                    context.fail(crate::CoreError::Limit("Lua heap limit exceeded".into()));
                }
                context.command("commit")?;
                Ok(true)
            },
        )
    }))
    .unwrap_or_else(|failure| Err(crate::error::CoreError::from_panic(failure)));
    match result {
        Ok(ok) => {
            lua_pushboolean(state, ok as c_int);
            lua_copy(state, -1, 1);
            lua_settop(state, -2);
            lua_gettop(state)
        }
        Err(error) => {
            let error = context.failure().unwrap_or(error);
            context.fail(error.clone());
            let _ = catch_unwind(AssertUnwindSafe(|| context.command("abort")));
            lua_settop(state, 0);
            lua_pushboolean(state, 0);
            if !push(state, &error.to_string()) {
                return 0;
            }
            if !push(state, error.code()) {
                return 0;
            }
            3
        }
    }
}
// Argument vectors preserve spaces, quotes and non-ASCII filenames on every
// platform. This is transport IO, separate from semantic request dispatch.
unsafe extern "C" fn scope_index(state: *mut LuaState) -> c_int {
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<String, crate::CoreError> {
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
            .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
        if !output.status.success() {
            return Err(format!(
                "syntax helper failed ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            )
            .into());
        }
        String::from_utf8(output.stdout).map_err(|e| crate::CoreError::Invalid(e.to_string()))
    }))
    .unwrap_or_else(|_| Err("syntax helper transport failed".into()));
    match result {
        Ok(value) => {
            if !push(state, &value) {
                return 0;
            }
            1
        }
        Err(error) => {
            lua_pushnil(state);
            if !push(state, &error.to_string()) {
                return 0;
            }
            2
        }
    }
}
unsafe extern "C" fn run_process(state: *mut LuaState) -> c_int {
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<String, crate::CoreError> {
        use std::{
            io::Write,
            process::{Command, Stdio},
        };
        let binary = string(state, 1)?;
        let args: Vec<String> = serde_json::from_str(&string(state, 2)?)
            .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
        let input = string(state, 3)?;
        let mut child = Command::new(binary)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
        let mut stdin = child.stdin.take().unwrap();
        let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
        let output = child
            .wait_with_output()
            .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
        writer
            .join()
            .map_err(|_| "process input writer panicked")?
            .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
        if !output.status.success() {
            return Err(format!(
                "helper failed ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            )
            .into());
        }
        String::from_utf8(output.stdout).map_err(|e| crate::CoreError::Invalid(e.to_string()))
    }))
    .unwrap_or_else(|_| Err("process transport failed".into()));
    match result {
        Ok(value) => {
            if !push(state, &value) {
                return 0;
            }
            1
        }
        Err(error) => {
            lua_pushnil(state);
            if !push(state, &error.to_string()) {
                return 0;
            }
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
            if !push(state, "cannot switch worker stdio to binary mode") {
                return 0;
            }
            return 2;
        }
    }
    lua_pushboolean(state, 1);
    1
}
// One fresh Lua VM per request, sharing only the disk store with the stable
// transport owner. Closing the VM releases every facade, closure and scope.
unsafe extern "C" fn isolated_request(state: *mut LuaState) -> c_int {
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<String, crate::CoreError> {
        let context = owner(state)?;
        let message = string(state, 1)?;
        let path = string(state, 2)?;
        let cpath = string(state, 3)?;
        context.store.reset_request();
        crate::context::isolated(Rc::clone(&context.store), || {
            let mut memory = Memory::default();
            if std::env::var("TYPEQL_LSP_RESTRICT").as_deref() == Ok("1") {
                memory.limit = std::env::var("TYPEQL_LSP_MEMORY_LIMIT_BYTES")
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .filter(|n| *n >= 1024 * 1024)
                    .unwrap_or(256 * 1024 * 1024);
            }
            let child = typeql_newstate(&mut memory);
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
            if typeql_openlibs(child) != 0 {
                return Err(crate::CoreError::Internal(string(child, -1)?));
            }
            let source=b"local message,path,cpath=...;package.path=path;package.cpath=cpath;io.stdout=io.stderr;io.output(io.stderr);print=function(...) local out={};for i=1,select('#',...) do out[i]=tostring(select(i,...)) end;io.stderr:write(table.concat(out,'\\t'),'\\n') end;local J=require('typeql.json');return J.encode(require('typeql.runtime.lsp_request').evaluate(J.decode(message)))";
            if luaL_loadbufferx(
                child,
                source.as_ptr().cast(),
                source.len(),
                c"@typeql-request".as_ptr(),
                c"t".as_ptr(),
            ) != 0
            {
                return Err(crate::CoreError::Internal(string(child, -1)?));
            }
            if !push(child, &message) {
                return Err(crate::CoreError::Limit(
                    "Lua request allocation failed".into(),
                ));
            }
            if !push(child, &path) {
                return Err(crate::CoreError::Limit(
                    "Lua request allocation failed".into(),
                ));
            }
            if !push(child, &cpath) {
                return Err(crate::CoreError::Limit(
                    "Lua request allocation failed".into(),
                ));
            }
            if lua_pcallk(child, 3, 1, 0, 0, None) != 0 {
                return Err(crate::CoreError::Internal(string(child, -1)?));
            }
            if memory.exhausted != 0 {
                return Err(crate::CoreError::Limit("Lua heap limit exceeded".into()));
            }
            string(child, -1)
        })
    }));
    match result {
        Ok(Ok(value)) => {
            if !push(state, &value) {
                return 0;
            }
            1
        }
        Ok(Err(error)) => {
            lua_pushnil(state);
            if !push(state, &error.to_string()) {
                return 0;
            }
            if !push(state, error.code()) {
                return 0;
            }
            3
        }
        Err(_) => {
            lua_pushnil(state);
            if !push(state, "request VM panicked") {
                return 0;
            }
            2
        }
    }
}
#[no_mangle]
pub unsafe extern "C" fn luaopen_typeql_core(state: *mut LuaState) -> c_int {
    let context = match catch_unwind(AssertUnwindSafe(crate::context::CoreContext::configured)) {
        Ok(Ok(context)) => context,
        result => {
            let error = match result {
                Ok(Err(error)) => error,
                Err(failure) => crate::error::CoreError::from_panic(failure),
                _ => unreachable!(),
            };
            lua_pushnil(state);
            if !push(state, &error.to_string()) {
                return 0;
            }
            return 2;
        }
    };
    let owner = Box::into_raw(Box::new(Some(Rc::new(context))));
    let mut module = Module {
        owner: owner.cast(),
        transferred: 0,
        release_context,
        request_data,
        command,
        isolated_request,
        run_process,
        scope_index,
        binary_stdio,
    };
    let top = lua_gettop(state);
    if typeql_module(state, &mut module) != 0 {
        if module.transferred == 0 {
            drop(Box::from_raw(owner));
        }
        // checkstack failed before the protected call; there is no error value.
        // Returning no results is safe even when there is no room for nil/error.
        if lua_gettop(state) == top {
            return 0;
        }
        lua_pushnil(state);
        lua_rotate(state, -2, 1);
        return 2;
    }
    1
}
