-- Transport only. Rust receives ordinary, versioned data, never Lua closures.
assert(_VERSION == 'Lua 5.4', 'TypeQL requires Lua 5.4')
local json = require('typeql.json')
local paths = require('typeql.paths')
local native=require('typeql._host')
assert(native.abi==3, 'incompatible TypeQL SDK ABI; rebuild the SDK')
local M={library=paths.normalize(assert(package.searchpath('typeql.native',package.path)))}
local function failure(message,code)
  if not code then return message end
  return setmetatable({message=message,code=code},{__tostring=function(self) return tostring(self.message) end})
end
M.environment_digest=function(value) return native.environment_digest(value) or json.null end
M.node_reference=native.node_reference;M.reference_generation=native.reference_generation
function M.project(spec,construct)
  local declarations=package.loaded['typeql.runtime.declarations']
  return native.project(spec,construct,declarations and declarations.flush)
end
function M.model_factory(factory,publication)
  if publication==false then return native.model_factory(factory) end
  local declarations=package.loaded['typeql.runtime.declarations'];if declarations then declarations.flush() end
  if publication==true then M.emit{operation='transport',method='factory_executing'} end
  M.emit{operation='module_graph',method='names_begin'}
  local result=table.pack(pcall(native.model_factory,factory))
  if publication==true then M.emit{operation='transport',method='factory_finished',success=result[1]} end
  if not result[1] then if declarations then declarations.discard_pending() end;error(result[2],0) end
  M.emit{operation='module_graph',method='names_finish'}
  return table.unpack(result,2,result.n)
end
M.construction_scope=native.construction_scope
M.transmissions=native.transmissions;M.same_store=native.same_store
M.transport_totals=native.transport_totals
function M.emit(request)
  local success,message,code=native.emit(request)
  if not success then error(failure(message,code),2) end
end
function M.module_begin(path)
  M.emit{operation='module_graph',method='clear_diagnostics',path=paths.source(path)}
end
function M.error_code(value) return type(value)=='table' and value.code or nil end
function M.observe(path,loaded_source)
  path=paths.normalize(path)
  M.request{operation='storage',method='file',path=path,loaded_source=loaded_source}
end
function M.observe_bytes(path) M.request{operation='storage',method='file_bytes',path=paths.normalize(path)} end
function M.scope_index(binary,path,bindings,source) return native.scope_index(path,bindings==true,source) end
function M.run_process(binary,args,input) return native.run_process(binary,args,input or '') end
function M.scalar(value)
  if type(value)=='number' and (value~=value or math.abs(value)==math.huge) then return {nonfinite=true} end
  return value
end
function M.request(request)
  local declarations=package.loaded['typeql.runtime.declarations']
  if declarations then declarations.flush() end
  local response,message,code=(request.operation=='storage' and request.method=='lexical_put' and request.return_id==false and native.emit or native.request)(request)
  local sets=package.loaded['typeql.dimensions.set']
  if sets and sets.transport_result then sets.transport_result(request,response~=nil) end
  if response==nil then
    local value=failure(message,code)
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
    local values=table.pack(xpcall(fn,function(err)
      if type(err)=='table' then err.message=debug.traceback(tostring(err),2);return err end
      return debug.traceback(tostring(err),2)
    end,table.unpack(args,1,args.n)))
    if not values[1] then error(values[2],0) end
    local declarations=package.loaded['typeql.runtime.declarations']
    if declarations then declarations.flush() end
    local definitions=package.loaded['typeql.runtime.definitions']
    if definitions then definitions.flush() end
    return table.unpack(values,2,values.n)
  end
  local result
  result=table.pack(native.command(body))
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
  local loader,path=lua_searcher(name)
  if type(loader)~='function' then return loader,path end
  return function(...)
    if name~='typeql' and not name:match('^typeql%.') then M.module_begin(path) end
    local values=table.pack(loader(...))
    local declarations=package.loaded['typeql.runtime.declarations']
    if type(declarations)=='table' then declarations.flush() end
    return table.unpack(values,1,values.n)
  end,path
end
return M
