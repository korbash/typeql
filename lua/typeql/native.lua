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
assert(native.abi==1, "incompatible TypeQL native ABI; rebuild the SDK")
local array_template, object_template = json.array(), json.object()
local M = {library=filename}
local function failure(message,code)
  if not code then return message end
  return setmetatable({message=message,code=code},{__tostring=function(self) return tostring(self.message) end})
end
function M.error_code(value) return type(value)=='table' and value.code or nil end
function M.isolated_request(message,path,cpath)
  local value,message,code=native.isolated_request(json.encode(message),path,cpath)
  if not value then return {ok=false,error=message,code=code} end
  return json.decode(value)
end
function M.require_rebind()
  M.request{operation='control',method='rebind'}
  error(failure('model binding required','rebind'),0)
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
  local response, message, code = native.request_data(request,json.null,array_template,object_template)
  local sets=package.loaded['typeql.dimensions.set']
  if sets and sets.transport_result then sets.transport_result(request,response~=nil) end
  if response==nil then error(failure(message,code), 2) end
  return response
end
function M.identity(kind,parts,distinct)
  return M.request{operation='storage',method='identity',kind=kind,parts=parts,distinct=distinct}
end
function M.command(fn,...)
  local args=table.pack(...)
  local result=table.pack(native.command(function()
    for name in pairs(package.loaded) do
      local path=package.searchpath(name,package.path)
      if path then M.observe(path) end
    end
    local values=table.pack(fn(table.unpack(args,1,args.n)))
    local definitions=package.loaded['typeql.runtime.definitions']
    if definitions then definitions.flush() end
    return table.unpack(values,1,values.n)
  end))
  for _,name in ipairs{'typeql.dimensions.set','typeql.types','typeql.ast'} do
    local module=package.loaded[name]
    if module and module.end_command then module.end_command() end
  end
  if not result[1] then error(failure(result[2],result[3]),0) end
  return table.unpack(result,2,result.n)
end
local lua_searcher=package.searchers[2]
package.searchers[2]=function(name)
  local path=package.searchpath(name,package.path)
  if path then M.observe(path) end
  return lua_searcher(name)
end
return M
