/* All allocating Lua output runs below lua_pcall, entirely in C. A Lua OOM
 * longjmp must never cross a Rust frame that owns a Vec, String or Rc. */
#include <stdint.h>
#include <stddef.h>
#include <stdlib.h>
#include <lua.h>
#include <lauxlib.h>
#include <lualib.h>
_Static_assert(sizeof(lua_Integer) == sizeof(int64_t), "TypeQL requires the standard 64-bit Lua integer ABI");
_Static_assert(sizeof(lua_Number) == sizeof(double), "TypeQL requires the standard double Lua number ABI");
#if LUA_VERSION_NUM != 504 || LUA_FLOAT_TYPE != LUA_FLOAT_DOUBLE
#error TypeQL requires the standard Lua 5.4 ABI
#endif
typedef lua_CFunction Callback;
typedef struct { size_t used, limit; int exhausted; } Memory;
static void *allocate(void *data, void *pointer, size_t old_size, size_t size) {
    Memory *memory = data;
    if (!pointer) old_size = 0;
    if (!size) { free(pointer); memory->used -= old_size; return NULL; }
    if (size > old_size && memory->limit && size - old_size > memory->limit - memory->used) {
        memory->exhausted = 1; return NULL;
    }
    void *result = realloc(pointer, size);
    if (result) memory->used = memory->used - old_size + size;
    else memory->exhausted = 1;
    return result;
}
lua_State *typeql_newstate(Memory *memory) { return lua_newstate(allocate, memory); }
int typeql_memory_exhausted(lua_State *state) {
    void *data;
    lua_Alloc allocator = lua_getallocf(state, &data);
    return allocator == allocate && ((Memory *)data)->exhausted;
}
void *typeql_owner(lua_State *state) { return lua_touserdata(state, lua_upvalueindex(1)); }
typedef struct {
    int kind;
    int64_t integer;
    double number;
    const char *text;
    size_t length;
} OutputOp;
typedef struct { const OutputOp *ops; size_t length; } Output;
static int emit(lua_State *state) {
    const Output *out = lua_touserdata(state, 1);
    for (size_t i = 0; i < out->length; ++i) {
        if (!lua_checkstack(state, 8)) return luaL_error(state, "TypeQL output exceeds the Lua stack limit");
        const OutputOp *op = &out->ops[i];
        switch (op->kind) {
        case 0: lua_pushnil(state); break;
        case 1: lua_pushvalue(state, 2); break;
        case 2: lua_pushboolean(state, (int)op->integer); break;
        case 3: lua_pushinteger(state, op->integer); break;
        case 4: lua_pushnumber(state, op->number); break;
        case 5: lua_pushlstring(state, op->text, op->length); break;
        case 6:
        case 7:
            lua_createtable(state, op->kind == 6 ? (int)op->integer : 0,
                op->kind == 7 ? (int)op->integer : 0);
            if (lua_getmetatable(state, op->kind == 6 ? 3 : 4)) lua_setmetatable(state, -2);
            break;
        case 8: lua_rawseti(state, -2, op->integer); break;
        case 9: lua_rawset(state, -3); break;
        }
    }
    return 1;
}
int typeql_output(lua_State *state, const OutputOp *ops, size_t length,
                  int null_index, int array_index, int object_index) {
    Output out = {ops, length};
    if (!lua_checkstack(state, 5)) return LUA_ERRMEM;
    lua_pushcclosure(state, emit, 0);
    lua_pushlightuserdata(state, &out);
    if (null_index) lua_pushvalue(state, null_index); else lua_pushnil(state);
    if (array_index) lua_pushvalue(state, array_index); else lua_pushnil(state);
    if (object_index) lua_pushvalue(state, object_index); else lua_pushnil(state);
    return lua_pcallk(state, 4, 1, 0, 0, NULL);
}
static int openlibs(lua_State *state) { luaL_openlibs(state); return 0; }
int typeql_openlibs(lua_State *state) {
    lua_pushcclosure(state, openlibs, 0);
    return lua_pcallk(state, 0, 0, 0, 0, NULL);
}
typedef struct {
    void *owner;
    int transferred;
    Callback release_context, request_data, command, isolated_request;
    Callback run_process, scope_index, binary_stdio;
} Module;
static int module(lua_State *state) {
    Module *m = lua_touserdata(state, 1);
    lua_createtable(state, 0, 8);
    lua_pushinteger(state, 1); lua_setfield(state, -2, "abi");
    lua_pushcclosure(state, m->run_process, 0); lua_setfield(state, -2, "run_process");
    lua_pushcclosure(state, m->scope_index, 0); lua_setfield(state, -2, "scope_index");
    lua_pushcclosure(state, m->binary_stdio, 0); lua_setfield(state, -2, "binary_stdio");
    void **owner = lua_newuserdatauv(state, sizeof(void *), 0);
    *owner = m->owner;
    lua_createtable(state, 0, 1);
    lua_pushcclosure(state, m->release_context, 0); lua_setfield(state, -2, "__gc");
    lua_setmetatable(state, -2);
    m->transferred = 1;
    lua_pushvalue(state, -1); lua_pushcclosure(state, m->command, 1); lua_setfield(state, -3, "command");
    lua_pushvalue(state, -1); lua_pushcclosure(state, m->isolated_request, 1); lua_setfield(state, -3, "isolated_request");
    lua_pushcclosure(state, m->request_data, 1); lua_setfield(state, -2, "request_data");
    return 1;
}
int typeql_module(lua_State *state, Module *m) {
    if (!lua_checkstack(state, 8)) return LUA_ERRMEM;
    lua_pushcclosure(state, module, 0);
    lua_pushlightuserdata(state, m);
    return lua_pcallk(state, 1, 1, 0, 0, NULL);
}
