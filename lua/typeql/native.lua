-- Transport only. Rust receives ordinary, versioned data, never Lua closures.
assert(_VERSION == 'Lua 5.4', 'TypeQL requires Lua 5.4')
local json = require('typeql.json')
local paths = require('typeql.paths')
local native=require('typeql._host')
assert(native.abi==11, 'incompatible TypeQL SDK ABI; rebuild the SDK')
local M={library=paths.normalize(assert(package.searchpath('typeql.native',package.path)))}
local function failure(message,code)
  if not code then return message end
  return setmetatable({message=message,code=code},{__tostring=function(self) return tostring(self.message) end})
end
M.execute_code=native.execute_code
M.source_open=native.source_open
M.node_reference=native.node_reference;M.reference_generation=native.reference_generation
M.model_factory=native.model_factory
M.file_use=native.file_use
M.file_context=native.file_context
M.file_access=native.file_access
M.construction_scope=native.construction_scope
function M.emit(request)
  local success,message,code=native.emit(request)
  if not success then error(failure(message,code),2) end
end
function M.error_code(value) return type(value)=='table' and value.code or nil end
function M.observe(path,loaded_source)
  path=paths.normalize(path)
  M.request{operation='storage',method='file',path=path,loaded_source=loaded_source}
end
function M.scalar(value)
  if type(value)=='number' and (value~=value or math.abs(value)==math.huge) then return {nonfinite=true} end
  return value
end
function M.request(request)
  local declarations=package.loaded['typeql.runtime.declarations']
  if declarations then declarations.flush() end
  local response,message,code=native.request(request)
  if response==nil then
    local value=failure(message,code)
    error(value, 2)
  end
  return response
end
function M.command(fn,...)
  local args=table.pack(...)
  local function body(callables)
    require('typeql.namespaces').saved_callables(callables)
    for name in pairs(package.loaded) do
      local path=package.searchpath(name,package.path)
      if path then M.observe(path) end
    end
    local values=table.pack(xpcall(fn,function(err)
      if type(err)=='table' then err.message=debug.traceback(tostring(err),2);return err end
      return debug.traceback(tostring(err),2)
    end,table.unpack(args,1,args.n)))
    if not values[1] then error(values[2],0) end
    local declarations=package.loaded['typeql.runtime.declarations']
    if declarations then declarations.finish_reads();declarations.flush() end
    return table.unpack(values,2,values.n)
  end
  local result
  result=table.pack(native.command(body))
  local namespaces=package.loaded['typeql.namespaces']
  if namespaces then namespaces.saved_callables({}) end
  if not result[1] then error(failure(result[2],result[3]),0) end
  return table.unpack(result,2,result.n)
end
local lua_searcher=package.searchers[2]
package.searchers[2]=function(name)
  local path=package.searchpath(name,package.path)
  if path then M.observe(path) end
  local loader,path=lua_searcher(name)
  if type(loader)~='function' then return loader,path end
  return function(...)
    local declarations=package.loaded['typeql.runtime.declarations']
    local previous=type(declarations)=='table' and declarations.begin_reads()
    local values=table.pack(pcall(loader,...))
    if type(declarations)=='table' then
      if values[1] then declarations.finish_reads(previous);declarations.flush()
      else declarations.cancel_reads(previous) end
    end
    if not values[1] then error(values[2],0) end
    return table.unpack(values,2,values.n)
  end,path
end
return M
