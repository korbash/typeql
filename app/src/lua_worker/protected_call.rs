use mlua::{ffi, Lua, Value as LuaValue};
use std::{
    cell::Cell,
    ffi::{c_int, c_void},
    ptr,
    rc::Rc,
};

struct Allocator {
    original: ffi::lua_Alloc,
    userdata: *mut c_void,
    failures: Cell<usize>,
}

pub(super) struct Monitor {
    // This clone keeps the main Lua state alive until its allocator is restored.
    _lua: Lua,
    state: *mut ffi::lua_State,
    allocator: Box<Allocator>,
}

impl Monitor {
    pub(super) fn failures(&self) -> usize {
        self.allocator.failures.get()
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        // mlua identifies its allocator by function pointer when closing the VM.
        unsafe {
            ffi::lua_setallocf(self.state, self.allocator.original, self.allocator.userdata);
        }
    }
}

unsafe extern "C" fn allocate(
    userdata: *mut c_void,
    previous: *mut c_void,
    old_size: usize,
    size: usize,
) -> *mut c_void {
    let allocator = unsafe { &*userdata.cast::<Allocator>() };
    let result = unsafe { (allocator.original)(allocator.userdata, previous, old_size, size) };
    if size != 0 && result.is_null() {
        allocator
            .failures
            .set(allocator.failures.get().wrapping_add(1));
    }
    result
}

unsafe fn failures(state: *mut ffi::lua_State) -> usize {
    let mut userdata = ptr::null_mut();
    let allocator = unsafe { ffi::lua_getallocf(state, &mut userdata) };
    if !ptr::fn_addr_eq(allocator, allocate as ffi::lua_Alloc) {
        return 0;
    }
    unsafe { &*userdata.cast::<Allocator>() }.failures.get()
}
pub(super) fn memory_error(error: &mlua::Error) -> bool {
    match error {
        mlua::Error::MemoryError(_) => true,
        mlua::Error::CallbackError { cause, .. }
        | mlua::Error::BadArgument { cause, .. }
        | mlua::Error::WithContext { cause, .. } => memory_error(cause),
        _ => false,
    }
}

pub(super) fn track(lua: &Lua, exhausted: &Rc<Cell<bool>>) -> mlua::Result<Monitor> {
    let exhausted = exhausted.clone();
    let mark = lua.create_function(move |_, (heap_failure, value): (bool, LuaValue)| {
        if heap_failure || matches!(value, LuaValue::Error(ref error) if memory_error(error)) {
            exhausted.set(true);
        }
        Ok(())
    })?;
    // These closures have Lua's base-library stack and continuation
    // contract. The marker observes the VM status before Lua returns the
    // same error object to the caller.
    let mut monitor = None;
    unsafe {
        lua.exec_raw::<()>(mark, |state| {
            ffi::lua_pushvalue(state, 1);
            ffi::lua_pushcclosure(state, pcall, 1);
            ffi::lua_setglobal(state, c"pcall".as_ptr());
            ffi::lua_pushcclosure(state, xpcall, 1);
            ffi::lua_setglobal(state, c"xpcall".as_ptr());

            let mut userdata = ptr::null_mut();
            let original = ffi::lua_getallocf(state, &mut userdata);
            let mut allocator = Box::new(Allocator {
                original,
                userdata,
                failures: Cell::new(0),
            });
            ffi::lua_setallocf(
                state,
                allocate,
                (allocator.as_mut() as *mut Allocator).cast(),
            );
            monitor = Some(Monitor {
                _lua: lua.clone(),
                state,
                allocator,
            });
        })?;
    }
    Ok(monitor.expect("allocator installed"))
}

unsafe extern "C-unwind" fn pcall(state: *mut ffi::lua_State) -> c_int {
    unsafe {
        ffi::luaL_checkany(state, 1);
        ffi::lua_pushboolean(state, 1);
        ffi::lua_insert(state, 1);
        let start = failures(state) as ffi::lua_KContext;
        let status = ffi::lua_pcallk(
            state,
            ffi::lua_gettop(state) - 2,
            ffi::LUA_MULTRET,
            0,
            start,
            Some(finish_pcall),
        );
        finish_pcall(state, status, start)
    }
}

unsafe extern "C-unwind" fn xpcall(state: *mut ffi::lua_State) -> c_int {
    unsafe {
        let count = ffi::lua_gettop(state);
        ffi::luaL_checktype(state, 2, ffi::LUA_TFUNCTION);
        ffi::lua_pushvalue(state, ffi::lua_upvalueindex(1));
        ffi::lua_pushvalue(state, 2);
        ffi::lua_pushcclosure(state, handle_error, 2);
        ffi::lua_replace(state, 2);
        ffi::lua_pushboolean(state, 1);
        ffi::lua_pushvalue(state, 1);
        // Keep the original function and handler below the protected call.
        ffi::lua_rotate(state, 3, 2);
        let start = failures(state) as ffi::lua_KContext;
        let status = ffi::lua_pcallk(
            state,
            count - 2,
            ffi::LUA_MULTRET,
            2,
            start,
            Some(finish_xpcall),
        );
        finish_xpcall(state, status, start)
    }
}

unsafe extern "C-unwind" fn handle_error(state: *mut ffi::lua_State) -> c_int {
    unsafe {
        // A Rust callback can return a typed memory error as a Lua value.
        // Observe it before the caller's error handler can transform it.
        ffi::lua_pushvalue(state, ffi::lua_upvalueindex(1));
        ffi::lua_pushboolean(state, 0);
        ffi::lua_pushvalue(state, 1);
        ffi::lua_call(state, 2, 0);
        ffi::lua_pushvalue(state, ffi::lua_upvalueindex(2));
        ffi::lua_pushvalue(state, 1);
        ffi::lua_call(state, 1, 1);
        1
    }
}

unsafe extern "C-unwind" fn finish_pcall(
    state: *mut ffi::lua_State,
    status: c_int,
    start: ffi::lua_KContext,
) -> c_int {
    unsafe { finish(state, status, start, 0) }
}

unsafe extern "C-unwind" fn finish_xpcall(
    state: *mut ffi::lua_State,
    status: c_int,
    start: ffi::lua_KContext,
) -> c_int {
    unsafe { finish(state, status, start, 2) }
}

unsafe fn finish(
    state: *mut ffi::lua_State,
    status: c_int,
    start: ffi::lua_KContext,
    extra: c_int,
) -> c_int {
    unsafe {
        if status == ffi::LUA_OK || status == ffi::LUA_YIELD {
            return ffi::lua_gettop(state) - extra;
        }
        ffi::lua_pushvalue(state, ffi::lua_upvalueindex(1));
        // Lua 5.4.8 also emits LUA_ERRMEM for an explicit error with its
        // interned memory-message string. Confirm an allocator refusal.
        let heap_failure = status == ffi::LUA_ERRMEM && failures(state) != start as usize;
        ffi::lua_pushboolean(state, heap_failure.into());
        ffi::lua_pushvalue(state, -3);
        ffi::lua_call(state, 2, 0);
        ffi::lua_pushboolean(state, 0);
        ffi::lua_pushvalue(state, -2);
        2
    }
}

#[cfg(test)]
#[test]
fn protected_calls_classify_the_vm_memory_status_without_using_error_text() {
    for call in ["pcall(f)", "xpcall(f, function(e) return e end)"] {
        let lua = Lua::new();
        let exhausted = Rc::new(Cell::new(false));
        lua.set_memory_limit(1024 * 1024).unwrap();
        let _monitor = track(&lua, &exhausted).unwrap();
        lua.load(format!(
            "local f = function() error('not enough memory', 0) end; local ok, message = {call}; assert(not ok and message == 'not enough memory')"
        )).exec().unwrap();
        assert!(!exhausted.get(), "{call} misclassified a user error");
        lua.load(format!(
            r#"
local thread = coroutine.create(function()
    local f = function() coroutine.yield('suspended'); return nil, 'resumed' end
    local ok, empty, resumed = {call}
    assert(ok and empty == nil and resumed == 'resumed')
end)
local ok, value = coroutine.resume(thread)
assert(ok and value == 'suspended')
assert(coroutine.resume(thread))
        "#
        ))
        .exec()
        .unwrap();
        lua.load(format!(
            "local f = function() return string.rep('x', 4 * 1024 * 1024) end; local ok = {call}; assert(not ok)"
        )).exec().unwrap();
        assert!(
            exhausted.get(),
            "{call} did not record Lua's memory failure"
        );
        exhausted.set(false);
        lua.globals()
            .set(
                "callback",
                lua.create_function(|_, ()| {
                    Err::<(), _>(mlua::Error::MemoryError("callback".into()))
                })
                .unwrap(),
            )
            .unwrap();
        lua.load(format!(
            "local f = callback; local ok = {call}; assert(not ok)"
        ))
        .exec()
        .unwrap();
        assert!(exhausted.get(), "{call} lost a callback memory error");
    }
}
