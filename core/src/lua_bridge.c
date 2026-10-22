/* All allocating Lua output runs below lua_pcall, entirely in C. A Lua OOM
 * longjmp must never cross a Rust frame that owns a Vec, String or Rc. */
#include <stdint.h>
#include <stddef.h>
typedef struct lua_State lua_State;
typedef int (*Callback)(lua_State *);
extern int lua_checkstack(lua_State *, int);
extern void lua_pushcclosure(lua_State *, Callback, int);
extern void lua_pushlightuserdata(lua_State *, void *);
extern void lua_pushvalue(lua_State *, int);
extern void lua_pushnil(lua_State *);
extern void lua_pushboolean(lua_State *, int);
extern void lua_pushinteger(lua_State *, int64_t);
extern void lua_pushnumber(lua_State *, double);
extern const char *lua_pushlstring(lua_State *, const char *, size_t);
extern void lua_createtable(lua_State *, int, int);
extern int lua_getmetatable(lua_State *, int);
extern int lua_setmetatable(lua_State *, int);
extern void lua_rawset(lua_State *, int);
extern void lua_rawseti(lua_State *, int, int64_t);
extern void lua_setfield(lua_State *, int, const char *);
extern void *lua_touserdata(lua_State *, int);
extern void *lua_newuserdatauv(lua_State *, size_t, int);
extern int lua_pcallk(lua_State *, int, int, int, intptr_t, void *);
extern int luaL_error(lua_State *, const char *, ...);
extern void luaL_openlibs(lua_State *);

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
    if (!lua_checkstack(state, 5)) return 1;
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
    if (!lua_checkstack(state, 8)) return 1;
    lua_pushcclosure(state, module, 0);
    lua_pushlightuserdata(state, m);
    return lua_pcallk(state, 1, 1, 0, 0, NULL);
}
