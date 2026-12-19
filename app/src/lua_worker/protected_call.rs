use mlua::{ffi, Lua, Value as LuaValue};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::{c_int, c_void},
    ptr,
    rc::Rc,
};

struct Allocator {
    original: ffi::lua_Alloc,
    userdata: *mut c_void,
    failures: Cell<usize>,
    objects: RefCell<ObjectOrder>,
}

// Use allocation order *only* to compare live Lua object keys. Never show
// these numbers: how much the VM allocated before a module ran can vary.
#[derive(Default)]
struct ObjectOrder {
    serial: ffi::lua_Integer,
    live: HashMap<usize, ffi::lua_Integer>,
}

impl ObjectOrder {
    fn allocated(&mut self, tag: c_int, address: usize, size: usize) {
        self.serial += 1;
        // Lua 5.4 exposes userdata at the end of its allocation, after a
        // variable-size header. Its last byte is unique even for zero-length
        // payloads. Tables, closures and the thread extraspace start at base.
        let key = if tag == ffi::LUA_TUSERDATA {
            address + size - 1
        } else {
            address
        };
        self.live.insert(key, self.serial);
    }

    fn moved_or_freed(&mut self, from: usize, old_size: usize, to: usize, size: usize) {
        if let Some(serial) = self.live.remove(&from) {
            if size != 0 {
                self.live.insert(to, serial);
            }
        } else if let Some(serial) = self.live.remove(&(from + old_size - 1)) {
            if size != 0 {
                self.live.insert(to + size - 1, serial);
            }
        }
    }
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
    } else if previous.is_null() {
        // lua_Alloc supplies a type tag instead of the old size on creation.
        // Ignore strings, buffers and other non-key allocations.
        let tag = old_size as c_int;
        if size != 0
            && matches!(
                tag,
                ffi::LUA_TTABLE | ffi::LUA_TFUNCTION | ffi::LUA_TTHREAD | ffi::LUA_TUSERDATA
            )
        {
            allocator
                .objects
                .borrow_mut()
                .allocated(tag, result as usize, size);
        }
    } else if previous != result || size != old_size {
        allocator.objects.borrow_mut().moved_or_freed(
            previous as usize,
            old_size,
            result as usize,
            size,
        );
    }
    result
}

unsafe extern "C-unwind" fn object_order(state: *mut ffi::lua_State) -> c_int {
    unsafe {
        let mut userdata = ptr::null_mut();
        let allocator = ffi::lua_getallocf(state, &mut userdata);
        if !ptr::fn_addr_eq(allocator, allocate as ffi::lua_Alloc) {
            return 0;
        }
        let key = match ffi::lua_type(state, 1) {
            ffi::LUA_TTHREAD => ffi::lua_getextraspace(ffi::lua_tothread(state, 1)) as usize,
            ffi::LUA_TUSERDATA => {
                ffi::lua_topointer(state, 1) as usize + ffi::lua_rawlen(state, 1) - 1
            }
            ffi::LUA_TTABLE | ffi::LUA_TFUNCTION => ffi::lua_topointer(state, 1) as usize,
            _ => return 0,
        };
        let objects = &(*userdata.cast::<Allocator>()).objects;
        let serial = objects.borrow().live.get(&key).copied();
        if let Some(serial) = serial {
            ffi::lua_pushinteger(state, serial);
            return 1;
        }
        0
    }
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
            ffi::lua_pushcfunction(state, object_order);
            ffi::lua_setfield(
                state,
                ffi::LUA_REGISTRYINDEX,
                c"typeql.object_order".as_ptr(),
            );

            let mut userdata = ptr::null_mut();
            let original = ffi::lua_getallocf(state, &mut userdata);
            let mut allocator = Box::new(Allocator {
                original,
                userdata,
                failures: Cell::new(0),
                objects: RefCell::default(),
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
fn moved_objects_keep_their_order_and_reused_addresses_get_a_new_order() {
    let mut objects = ObjectOrder::default();
    objects.allocated(ffi::LUA_TTABLE, 128, 64);
    objects.allocated(ffi::LUA_TUSERDATA, 256, 64);
    objects.moved_or_freed(128, 64, 512, 96);
    objects.moved_or_freed(256, 64, 256, 96);
    objects.allocated(ffi::LUA_TFUNCTION, 128, 64);
    assert_eq!(objects.live[&512], 1);
    assert_eq!(objects.live[&351], 2);
    assert_eq!(objects.live[&128], 3);
    objects.moved_or_freed(512, 96, 0, 0);
    objects.moved_or_freed(256, 96, 0, 0);
    objects.moved_or_freed(128, 64, 0, 0);
    assert!(objects.live.is_empty());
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
