-- Transport only. Rust receives ordinary, versioned data, never Lua closures.
assert(_VERSION == 'Lua 5.4', 'TypeQL requires Lua 5.4')
local json = require('typeql.json')
local paths = require('typeql.paths')
local native=require('typeql._host')
assert(native.abi==3, 'incompatible TypeQL SDK ABI; rebuild the SDK')
local M={library=paths.normalize(assert(package.searchpath('typeql.native',package.path)))}
local control_failure
local function failure(message,code)
  if not code then return message end
  return setmetatable({message=message,code=code},{__tostring=function(self) return tostring(self.message) end})
end
function M.error_code(value) return type(value)=='table' and value.code or nil end
function M.require_rebind()
  M.request{operation='control',method='rebind'}
  error(failure('model binding required','rebind'),0)
end
function M.observe(path,overlay)
  path=paths.normalize(path)
  M.request{operation='storage',method='file',path=path,overlay=overlay}
end
function M.scope_index(binary,path,bindings) return native.scope_index(path,bindings==true) end
function M.run_process(binary,args,input) return native.run_process(binary,args,input or '') end
function M.scalar(value)
  if type(value)=='number' and (value~=value or math.abs(value)==math.huge) then return {nonfinite=true} end
  return value
end
function M.request(request)
  local response,message,code=native.request(request)
  local sets=package.loaded['typeql.dimensions.set']
  if sets and sets.transport_result then sets.transport_result(request,response~=nil) end
  if response==nil then
    local value=failure(message,code)
    if code=='model-pending' or code=='binding-pending' then control_failure=value end
    error(value, 2)
  end
  return response
end
function M.identity(kind,parts,distinct)
  return M.request{operation='storage',method='identity',kind=kind,parts=parts,distinct=distinct}
end
function M.command(fn,...)
  local args=table.pack(...)
  local function body()
    for name in pairs(package.loaded) do
      local path=package.searchpath(name,package.path)
      if path then M.observe(path) end
    end
    local values=table.pack(fn(table.unpack(args,1,args.n)))
    local definitions=package.loaded['typeql.runtime.definitions']
    if definitions then definitions.flush() end
    return table.unpack(values,1,values.n)
  end
  local result
  control_failure=nil
  result=table.pack(native.command(body))
  if control_failure then result=table.pack(false,control_failure) end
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
