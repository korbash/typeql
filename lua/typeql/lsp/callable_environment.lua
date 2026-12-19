-- Each cross-file invocation gets its own copy of the captured Lua state.
-- Preserve aliases and shared upvalues inside that invocation.
local N=require('typeql.native')
local sandbox=require('typeql.lsp.sandbox')
local namespaces=require('typeql.namespaces')
local D=require('typeql.dimensions.core')
local tables=require('typeql.table')
local J=require('typeql.json')
local M={}
local function user_closure(fn)
  -- Includes model helpers produced by load() and ordered pairs().
  return sandbox.is_iterator(fn) or N.capture_callable(fn)
end
-- Shared with instantiation. Only Lua closures defined by model code have
-- user captures. The names of their upvalues play no role in this walk.
local function visit_upvalues(fn,visit)
  local index=1
  while true do
    local name,entry=debug.getupvalue(fn,index)
    if not name then return end
    visit(entry,index)
    index=index+1
  end
end
-- Walk just the closures exported by this execution. Tables can be cyclic,
-- arbitrarily deep and shared between exports. Never invoke user metamethods.
function M.visit_symbols(exports,visit)
  local seen,stack={},{}
  local function push(value)
    local kind=type(value)
    if (kind=='function' or kind=='table') and not seen[value] then
      seen[value]=true
      stack[#stack+1]=value
    end
  end
  for _,entry in pairs(exports) do push(entry.fn) end
  while #stack>0 do
    local value=table.remove(stack)
    if type(value)=='function' then
      -- A history factory is a symbolic leaf. Its SDK closure is never
      -- inspected, but a user function can capture the family reference.
      visit(value)
      local env=sandbox.stateful_default(value)
      if env then push(env)
      elseif user_closure(value) then visit_upvalues(value,push) end
    elseif D.is(value) then
      push(visit(D.qualified_receiver(value) or value))
    elseif D.is_value(value) then
      local fact=D.fact_state(value)
      push(fact.type);push(fact.expression)
    elseif tables.capture_state(value) then
      push(tables.capture_state(value))
    elseif not namespaces.state(value) then
      for key,entry in next,value do push(key);push(entry) end
      if not sandbox.environment_defaults(value) then push(debug.getmetatable(value)) end
    end
  end
end
function M.instantiate(target)
  local copies,upvalues={},{}
  local function clone(value)
    local kind=type(value)
    if kind=='thread' or (kind=='function' and N.wrapped_coroutine(value)) then
      error('exported Lua functions cannot capture coroutines',0)
    end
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
      local destination=namespaces.detached_destination(value)
      if destination then copies[value]=destination;return destination end
      if tables.capture_state(value) then return tables.detached(value,result,clone) end
      if D.sets.is(value) and D.stored_owner(value) then
        result=D.detached_dimension(value,clone)
        copies[value]=result
        return result
      end
      if D.is(value) or D.is_value(value) or rawequal(value,J.null) or rawequal(value,tables.unused) then
        copies[value]=value
        return value
      end
      -- Cloned entries may become keys. Their allocation order must not
      -- inherit the provider VM's raw hash iteration, even for string keys.
      for _,key in ipairs(sandbox.ordered_keys(value)) do
        local entry=rawget(value,key)
        -- Copy customizations but retain fresh closures for environment APIs.
        if not defaults or type(entry)=='table' or not rawequal(entry,rawget(defaults,key)) then
          result[clone(key)]=clone(entry)
        end
      end
      if defaults then return result end
      return debug.setmetatable(result,clone(debug.getmetatable(value)))
    end
    local env,name=sandbox.stateful_default(value)
    if env then return sandbox.environment_defaults(clone(env))[name] end
    if not user_closure(value) then return value end -- SDK or standard library function
    local result=N.clone_callable(value)
    if sandbox.is_iterator(value) then sandbox.mark_iterator(result) end
    copies[value]=result
    visit_upvalues(value,function(entry,index)
      local id=debug.upvalueid(value,index)
      local previous=upvalues[id]
      if previous then
        debug.upvaluejoin(result,index,previous[1],previous[2])
      else
        upvalues[id]={result,index}
        debug.setupvalue(result,index,clone(entry))
      end
    end)
    return result
  end
  return clone(target)
end
return M
