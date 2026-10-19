-- Ordinary Lua function calls shared by web and editor previews.
local D=require('typeql.dimensions.core')
local json=require('typeql.json')
local M={}
local function keys(map) local out={};for k in pairs(map) do out[#out+1]=k end;table.sort(out,function(a,b)return tostring(a)<tostring(b) end);return out end
function M.encode(value,context)
  if D.is(value) then return {path=assert(context.paths[value],'value needs a registered path')} end
  if type(value)~='table' then return value end
  local out=#value>0 and json.array() or json.object()
  for k,v in pairs(value) do out[k]=M.encode(v,context) end
  return out
end
function M.resolve_input(registry,selector)
  local value=require('typeql.inspection_registry').resolve(registry,selector.path)
  if type(value)=='function' and selector.arguments then value=M.invoke(registry,value,selector.arguments) end
  if selector.field then
    assert(type(selector.field)=='string' and selector.field:match('^[%a_][%w_]*$'),'invalid result field')
    value=value[selector.field]
  end
  return value
end
local function resolve(registry,value)
  if value==json.null then return nil end
  if type(value)~='table' then return value end
  if value.path then return M.resolve_input(registry,value) end
  local out={};for k,v in pairs(value) do out[k]=resolve(registry,v) end;return out
end
function M.invoke(registry,fn,args)
  assert(type(fn)=='function','expected a Lua function')
  assert(type(args or {})=='table','arguments must be an object')
  args=args or {}
  local definitions=package.loaded['typeql.runtime.definitions']
  local saved=definitions and definitions.function_info(fn)
  local info=saved and {nparams=#saved.parameters} or debug.getinfo(fn,'u')
  local values,accepted={},{}
  for i=1,info.nparams do
    local name=saved and saved.parameters[i] or debug.getlocal(fn,i) or ('arg'..i)
    accepted[name]=true;values[i]=resolve(registry,args[name])
  end
  for name in pairs(args) do assert(accepted[name],'unknown argument '..tostring(name)) end
  return D.scope.with({values={registry=registry}},function()
    if definitions then return definitions.call(fn,table.unpack(values,1,info.nparams)) end
    return fn(table.unpack(values,1,info.nparams))
  end)
end
function M.build(registry,path,configuration)
  configuration=configuration or {}
  local value=require('typeql.inspection_registry').resolve(registry,path)
  if type(value)=='function' then value=M.invoke(registry,value,configuration.arguments or {})
  else assert(not configuration.arguments or next(configuration.arguments)==nil,'dimension does not accept arguments') end
  assert(D.is(value),'function must return a dimension or metric to build a query')
  return value
end
function M.code(path, signature, arguments, options)
  options=options or {}
  local config = { arguments = arguments }
  local function lua(value, depth)
    if type(value)=='string' then return string.format('%q',value) end
    if type(value)~='table' then return tostring(value) end
    if next(value)==nil then return '{}' end
    local lines={'{'}
    for _,key in ipairs(keys(value)) do
      local reserved=type(key)=='string' and (' and break do else elseif end false for function goto if in local nil not or repeat return then true until while '):find(' '..key..' ',1,true)
      local prefix=type(key)=='number' and '' or (not reserved and key:match('^[%a_][%w_]*$') and key..' = ' or '['..lua(key,0)..'] = ')
      lines[#lines+1]=string.rep('  ',depth+1)..prefix..lua(value[key],depth+1)..','
    end
    lines[#lines+1]=string.rep('  ',depth)..'}'
    return table.concat(lines,'\n')
  end
  local entrypoint=options.entrypoint or (options.namespace and options.namespace..'.project') or os.getenv('TYPEQL_PROJECT_MODULE') or 'project'
  return 'local model = require('..string.format('%q',entrypoint)..')()\n'
    ..'local result = require("typeql.interaction").build(\n  model, '..string.format('%q',path)..', '..lua(config,1)..'\n)\n'
    ..'return result'
end
return M
