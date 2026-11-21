-- Transport only. Rust receives ordinary, versioned data, never Lua closures.
assert(_VERSION == 'Lua 5.4', 'TypeQL requires Lua 5.4')
local json = require('typeql.json')
local paths = require('typeql.paths')
local native=require('typeql._host')
assert(native.abi==12, 'incompatible TypeQL SDK ABI; rebuild the SDK')
local M={library=paths.normalize(assert(package.searchpath('typeql.native',package.path)))}
local error_mt={__tostring=function(self) return tostring(self.message) end}
local function failure(message,code)
  if not code then return message end
  return setmetatable({message=message,cause=message,code=code},error_mt)
end
function M.capture_failure(value)
  if getmetatable(value)==error_mt then return value end
  local message=tostring(value)
  local cause=message
  -- Lua adds the source prefix to string errors. Match it to a live
  -- diagnostic frame; the remainder is user data, including all newlines.
  if type(value)=='string' then
    for level=2,64 do
      local site=debug.getinfo(level,'Sl')
      if not site then break end
      if site.currentline>0 then
        local prefix=site.short_src..':'..site.currentline..': '
        if message:sub(1,#prefix)==prefix then cause=message:sub(#prefix+1);break end
      end
    end
  end
  return setmetatable({cause=cause,message=debug.traceback(message,2),original=value},error_mt)
end
function M.error_cause(value) return getmetatable(value)==error_mt and value.cause or tostring(value) end
function M.error_value(value)
  if getmetatable(value)==error_mt and not value.code then return value.original end
  return value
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
function M.error_code(value) return getmetatable(value)==error_mt and value.code or nil end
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
local observing=false
function M.command(fn,...)
  local args=table.pack(...)
  local was_observing=observing
  local function body(callables)
    observing=true
    require('typeql.namespaces').saved_callables(callables)
    for name in pairs(package.loaded) do
      local path=package.searchpath(name,package.path)
      if path then M.observe(path) end
    end
    local values=table.pack(xpcall(fn,M.capture_failure,table.unpack(args,1,args.n)))
    if not values[1] then error(values[2],0) end
    local declarations=package.loaded['typeql.runtime.declarations']
    if declarations then declarations.finish_reads();declarations.flush() end
    return table.unpack(values,2,values.n)
  end
  local result=table.pack(native.command(body))
  observing=was_observing
  local namespaces=package.loaded['typeql.namespaces']
  if namespaces then namespaces.saved_callables({}) end
  if not result[1] then error(failure(result[2],result[3]),0) end
  return table.unpack(result,2,result.n)
end
local lua_searcher=package.searchers[2]
package.searchers[2]=function(name)
  local path=package.searchpath(name,package.path)
  if path and observing then M.observe(path) end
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
