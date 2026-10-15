-- Formula construction and Lua callbacks only; Rust owns temporal semantics.
local S=require('typeql.dimensions.set')
local E=require('typeql.metric')
local T=require('typeql.types')
local native=require('typeql.native')
local json=require('typeql.json')
local M={}
local builtin_names={'Year','Quarter','Month','Week','Day','Hour','Minute','Second','Time',
  'Weeks','Days','Hours','Minutes','Seconds','Duration','Years','Quarters','Months','CalendarDuration','Null','Number','Integer'}
local builtin_types,builtins={},{}
for _,name in ipairs(builtin_names) do builtin_types[#builtin_types+1]=S[name];builtins[name]=S.state(S[name]).key end
local function request(method,a,b,options)
  options=options or {};local types={};for _,t in ipairs(builtin_types) do types[#types+1]=t end
  for _,t in ipairs(options.types or {}) do types[#types+1]=t end
  options.types=types;options.builtins=builtins
  return S.request('temporal_'..method,a,b,options)
end
local function optional(value) if value==json.null then return nil end;return value end
local info_cache=setmetatable({}, {__mode='k'})
function M.info(t)
  if info_cache[t] then return optional(info_cache[t]) end
  local value=request('info',t)
  if value~=json.null then value.type=S.from_key(value.type) end
  info_cache[t]=value
  return optional(value)
end
function M.parts(value) return optional(native.request{operation='temporal',method='parts',value=value}) end
function M.normalize(value) return native.request{operation='temporal',method='normalize',value=value} end
function M.accepts(t,value) return optional(request('accepts',t,nil,{value=value})) end
function M.instant(raw)
  local call=native.request{operation='temporal',method='instant_cast',kind=T.state(E.state(raw).type).kind}
  return call=='cast' and E.dimension_cast(raw,T.datetime) or E.scalar_call(raw,call,T.datetime)
end
function M.install(C)
  local function result(raw,key,a,b)
    local t=S.from_key(key)
    return C.wrap(E.dimension_cast(raw,t),t,C.source_of(a) or C.source_of(b))
  end
  function M.duration(name,value)
    local plan=request('duration',nil,nil,{name=name,value=native.scalar(value)})
    local t=S.from_key(plan.type)
    return C.wrap(E.literal(nil,plan.value,nil,t),t)
  end
  function M.method(receiver,key)
    local plan=optional(request('method',C.type_of(receiver),nil,{name=key}))
    if not plan then return nil end
    return function()
      if plan.action=='identity' then return receiver end
      local raw=C.unwrap(receiver)
      if plan.action=='round' then raw=E.scalar_call(M.instant(raw),plan.call,T.datetime) end
      return result(raw,plan.type,receiver)
    end
  end
end
return M
