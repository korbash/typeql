-- Each cross-file invocation gets its own copy of the captured Lua state.
-- Preserve aliases and shared upvalues inside that invocation.
local N=require('typeql.native')
local sandbox=require('typeql.lsp.sandbox')
local namespaces=require('typeql.namespaces')
local D=require('typeql.dimensions.core')
local tables=require('typeql.table')
local J=require('typeql.json')
local M={}
function M.instantiate(target)
  local copies,upvalues={},{}
  local function clone(value)
    local kind=type(value)
    if kind=='thread' then error('exported Lua functions cannot capture coroutines',0) end
    if kind~='table' and kind~='function' then return value end
    if copies[value] then return copies[value] end
    if kind=='table' then
      local defaults=sandbox.environment_defaults(value)
      local result=defaults and sandbox.environment() or {}
      copies[value]=result
      local ns=namespaces.state(value)
      if ns then
        result=namespaces.detached(value)
        copies[value]=result
        return result
      end
      if D.is(value) or tables.state(value) or rawequal(value,J.null) or rawequal(value,tables.unused) then
        copies[value]=value
        return value
      end
      if defaults then
        for key,entry in next,value do
          -- A provider may customize its library copies before publishing.
          -- Copy those values and retain fresh closures for environment APIs.
          if type(entry)=='table' or not rawequal(entry,rawget(defaults,key)) then
            result[clone(key)]=clone(entry)
          end
        end
        return result
      end
      for key,entry in next,value do result[clone(key)]=clone(entry) end
      return debug.setmetatable(result,clone(debug.getmetatable(value)))
    end
    local env,name=sandbox.stateful_default(value)
    if env then return sandbox.environment_defaults(clone(env))[name] end
    if not N.callable_file(value) then return value end -- SDK or standard library function
    local result=N.clone_callable(value)
    copies[value]=result
    local index=1
    while true do
      local name,entry=debug.getupvalue(value,index)
      if not name then break end
      local id=debug.upvalueid(value,index)
      local previous=upvalues[id]
      if previous then
        debug.upvaluejoin(result,index,previous[1],previous[2])
      else
        upvalues[id]={result,index}
        debug.setupvalue(result,index,clone(entry))
      end
      index=index+1
    end
    return result
  end
  return clone(target)
end
return M
