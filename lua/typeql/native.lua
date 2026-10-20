-- Transport only. Rust receives ordinary, versioned data, never Lua closures.
assert(_VERSION == 'Lua 5.4', 'TypeQL requires Lua 5.4')
local json = require('typeql.json')
local paths = require('typeql.paths')
local path = paths.normalize(assert(package.searchpath('typeql.native', package.path)))
local directory = path:match('^(.*)/[^/]+$')
local adjacent=directory .. '/' .. paths.native_filename
local file=io.open(adjacent,'rb')
if file then file:close() end
local filename = os.getenv('TYPEQL_CORE_LIBRARY') or (file and adjacent)
  or assert(package.searchpath('typeql._native',package.cpath),'cannot find TypeQL Rust core; from the SDK run cargo run --manifest-path app/Cargo.toml --features dev --bin typeql-dev -- native')
local loader, failure = package.loadlib(filename, 'luaopen_typeql_core')
assert(loader, 'cannot load TypeQL Rust core; from the SDK run cargo run --manifest-path app/Cargo.toml --features dev --bin typeql-dev -- native: ' .. tostring(failure))
local native, storage_failure = loader()
assert(native, storage_failure)
local array_template, object_template = json.array(), json.object()
local M = {library=filename}
local failed_command=false
local rebind_requested=false
function M.isolated_request(message,path,cpath)
  local value,failure=native.isolated_request(json.encode(message),path,cpath)
  if not value then return {ok=false,error=failure,code=tostring(failure):find('semantic owner generation changed',1,true) and 'restart' or nil} end
  return json.decode(value)
end
function M.require_rebind()
  rebind_requested=true
  error({typeql_control='rebind'},0)
end
function M.observe(path,overlay)
  path=paths.normalize(path)
  M.request{operation='storage',method='file',path=path,overlay=overlay}
end
function M.scope_index(binary, path, bindings)
  local output, failure = native.scope_index(binary, path, bindings)
  assert(output, failure)
  return json.decode(output)
end
function M.run_process(binary,args,input)
  local output,failure=native.run_process(binary,json.encode(args),input or '')
  assert(output,failure)
  return output
end
function M.binary_stdio() return assert(native.binary_stdio()) end
function M.scalar(value)
  if type(value)=='number' and (value~=value or math.abs(value)==math.huge) then return {nonfinite=true} end
  return value
end
function M.request(request)
  local response, failure = native.request_data(request,json.null,array_template,object_template)
  local sets=package.loaded['typeql.dimensions.set']
  if sets and sets.transport_result then sets.transport_result(request,response~=nil) end
  if response==nil then error(failure, 2) end
  return response
end
function M.identity(kind,parts,distinct)
  return M.request{operation='storage',method='identity',kind=kind,parts=parts,distinct=distinct}
end
function M.command(fn,...)
  assert(not failed_command,'semantic command was rolled back; restart its Lua owner')
  M.request{operation='storage',method='begin'}
  local result=table.pack(xpcall(function(...)
    for name in pairs(package.loaded) do
      local path=package.searchpath(name,package.path)
      if path then M.observe(path) end
    end
    return fn(...)
  end,debug.traceback,...))
  if rebind_requested then result={n=2,false,{typeql_control='rebind'}} end
  local ok,failure=pcall(function()
    local definitions=package.loaded['typeql.runtime.definitions']
    if result[1] and definitions then definitions.flush() end
    M.request{operation='storage',method=result[1] and 'commit' or 'abort'}
  end)
  for _,name in ipairs{'typeql.dimensions.set','typeql.types','typeql.ast'} do
    local module=package.loaded[name]
    if module and module.end_command then module.end_command() end
  end
  if not ok then
    failed_command=true
    pcall(M.request,{operation='storage',method='abort'})
    error(failure,0)
  end
  if not result[1] then failed_command=true;error(result[2],0) end
  return table.unpack(result,2,result.n)
end
local lua_searcher=package.searchers[2]
package.searchers[2]=function(name)
  local path=package.searchpath(name,package.path)
  if path then M.observe(path) end
  return lua_searcher(name)
end
return M
