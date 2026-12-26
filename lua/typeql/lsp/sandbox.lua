-- Model code runs in a sandbox (semantics §3.3). It sees the pure parts of the
-- standard library and `tq`; there is no `io` or `os`. Every module receives its
-- own copies of those tables, so a change made by one module, including rawset,
-- is invisible to other modules, to later rebuilds and to the SDK itself, which
-- keeps its own references. Trusted SDK specifications keep the process globals.
local M={}
require('typeql')
require('typeql.util').install_syntax_markers(require('typeql.runtime.declarations'))
local environments=setmetatable({},{__mode='k'})
debug.getregistry()['typeql.environments']=environments
local stateful_defaults=setmetatable({},{__mode='k'})
local iterators=setmetatable({},{__mode='k'})
function M.is_iterator(fn) return iterators[fn] end
function M.mark_iterator(fn) iterators[fn]=true end
function M.environment_defaults(env) return environments[env] end
function M.stateful_default(fn)
  local binding=stateful_defaults[fn]
  if binding then return binding[1],binding[2] end
end
local base=_G
local load_text=load
local function copy(value) local result={};for k,v in pairs(value) do result[k]=v end;return result end
local pure_libraries={'string','table','math','utf8','coroutine'}
local base_functions={'assert','error','pcall','xpcall','ipairs','pairs','next','select','tonumber','tostring','type',
  'rawequal','rawget','rawset','rawlen','setmetatable','print','collectgarbage','_VERSION'}
-- A module result depends only on saved sources (semantics §3.3): random
-- numbers, heap statistics and object addresses are not inputs.
local function unavailable(name)
  return function() error(name..' is unavailable to model code: a module result depends only on saved sources',2) end
end
local raw_tostring,raw_format,raw_type,raw_getmetatable,raw_get,find=tostring,string.format,type,debug.getmetatable,rawget,string.find
local addressed={table=true,['function']=true,thread=true,userdata=true}
-- Display order is local to the module and independent of key comparisons.
-- __name replaces just the prefix; even a named object has an address in
-- Lua's default tostring. Preserve explicit __tostring implementations.
local function ordinal_tostring()
  local fallback={}
  return function(...)
    local value=...
    local kind=raw_type(value)
    if select('#',...)==0 or not addressed[kind] then return raw_tostring(...) end
    local mt=raw_getmetatable(value)
    if mt and raw_get(mt,'__tostring')~=nil then return raw_tostring(value) end
    local name=mt and raw_get(mt,'__name')
    local number=require('typeql.runtime.definitions').display_ordinal(value,fallback)
    return (raw_type(name)=='string' and name or kind)..': #'..number
  end
end

-- Library functions without upvalues and the main thread can predate our
-- allocator. Give them a fixed order before objects created by model code.
local raw_next,raw_pairs,raw_sort=next,pairs,table.sort
local native_order=debug.getregistry()['typeql.object_order']
local builtins={}
do
  local index=math.mininteger
  local function register(value)
    if addressed[raw_type(value)] and not builtins[value] then
      index=index+1;builtins[value]=index
    end
  end
  for _,name in ipairs(base_functions) do register(base[name]) end
  for _,name in ipairs(pure_libraries) do
    local names={}
    for key in raw_next,base[name] do names[#names+1]=key end
    raw_sort(names)
    for _,key in ipairs(names) do register(base[name][key]) end
  end
  register(coroutine.running())
  register(ipairs({}))
  register(utf8.codes(''))
  register(utf8.codes('',true))
end
local function object_order(value)
  return builtins[value] or (native_order and native_order(value))
    or error('missing Lua object order; rebuild the SDK with its matching worker',0)
end
-- Raw hash iteration is process-dependent. Both sides of a comparison must
-- already have an order, even if neither object has ever been shown.
local key_rank={number=1,string=2,boolean=3}
local function before(a,b)
  local ra,rb=key_rank[raw_type(a)] or 4,key_rank[raw_type(b)] or 4
  if ra~=rb then return ra<rb end
  if ra==1 or ra==2 then return a<b end
  if ra==3 then return a==false and b==true end
  return object_order(a)<object_order(b)
end
function M.ordered_keys(t)
  local list,key={},raw_next(t)
  while key~=nil do list[#list+1]=key;key=raw_next(t,key) end
  raw_sort(list,before)
  return list
end
local function ordered_iteration()
  local function pairs(t)
    local mt=raw_getmetatable(t)
    if raw_type(t)~='table' or (mt and raw_get(mt,'__pairs')~=nil) then
      local step,state,first=raw_pairs(t)
      if step~=raw_next then return step,state,first end
      -- A read-only SDK proxy exposes its backing table through pairs().
      t=state
    end
    local list,i=M.ordered_keys(t),0
    local function step()
      while true do
        i=i+1
        local key=list[i]
        if key==nil then return nil end
        local value=raw_get(t,key)
        if value~=nil then return key,value end
      end
    end
    M.mark_iterator(step)
    return step,t,nil
  end
  -- The smallest key after `key`, in the same order as pairs.
  local function next(t,key)
    if raw_type(t)~='table' then return raw_next(t,key) end
    -- Validate invalid keys, but never take Lua's hash-order successor of
    -- a key that has just been deleted.
    if key~=nil and raw_get(t,key)==nil then raw_next(t,key) end
    local best,candidate=nil,raw_next(t)
    while candidate~=nil do
      if (key==nil or before(key,candidate)) and (best==nil or before(candidate,best)) then best=candidate end
      candidate=raw_next(t,candidate)
    end
    if best==nil then return nil end
    return best,raw_get(t,best)
  end
  return pairs,next
end
-- String methods use the VM's shared library, including inside a coroutine.
-- Keep the active module's labels for both string.format and (fmt):format.
local format_show=ordinal_tostring()
local function deterministic_format(text,...)
  if raw_type(text)~='string' or not find(text,'%%[-+ #0]*%d*%.?%d*[ps]') then
    return raw_format(text,...)
  end
  local args,index=nil,0
  for spec in text:gmatch('%%[-+ #0]*%d*%.?%d*(.)') do
    if spec=='p' then
      error("string.format('%p') is unavailable to model code: a module result depends only on saved sources",2)
    elseif spec~='%' then
      index=index+1
      if spec=='s' then
        local value=select(index,...)
        if addressed[raw_type(value)] then
          args=args or table.pack(...)
          args[index]=format_show(value)
        end
      end
    end
  end
  if args then return raw_format(text,table.unpack(args,1,args.n)) end
  return raw_format(text,...)
end
-- Strings index the process string table: `('%p'):format(t)` is covered too.
string.format=deterministic_format
-- Resolve the missing operation at access time so a tail call still has a
-- source location after Lua removes the caller's stack frame.
local function removed_require()
  local scope=require('typeql.dimensions.scope')
  local access=scope.location()
  return function()
    local where=scope.location()
    if where.path=='<runtime>' then where=access end
    local message=where.path..':'..where.line..': require is unavailable in TypeQL model files; use tq.use for exported functions'
    local definitions=require('typeql.runtime.definitions')
    definitions.forbidden=definitions.forbidden or message
    error(message,0)
  end
end
local function set_local_field(value,key,field)
  local D=require('typeql.dimensions.core')
  if D.is(value) or D.is_value(value) or require('typeql.namespaces').state(value)
    or require('typeql.table').capture_state(value) or rawequal(value,require('typeql.table').unused) then
    error('rawset cannot change a TypeQL object',2)
  end
  return rawset(value,key,field)
end
local function strict(env,show)
  local declared={}
  for name in pairs(env) do declared[name]=true end
  return setmetatable(env,{
    __index=function(_,name)
      if declared[name] then return nil end
      if name=='require' then return removed_require() end
      error('undeclared global '..show(name),2)
    end,
    __newindex=function(self,name,value) declared[name]=true;rawset(self,name,value) end,
  })
end
function M.environment(values)
  local env=values or {}
  env.tq=require('typeql.api')()
  for _,name in ipairs(base_functions) do
    if env[name]==nil then env[name]=base[name] end
  end
  env.rawset=set_local_field
  local libraries={}
  for _,name in ipairs(pure_libraries) do libraries[name]=copy(base[name]);env[name]=libraries[name] end
  libraries.math.random=unavailable('math.random')
  libraries.math.randomseed=unavailable('math.randomseed')
  libraries.string.format=deterministic_format
  -- A full collection changes no result; options that report heap state do.
  local show=ordinal_tostring()
  local raw_collect=base.collectgarbage
  env.collectgarbage=function(option)
    if option==nil or option=='collect' then raw_collect('collect');return 0 end
    error("collectgarbage('"..show(option).."') is unavailable to model code: a module result depends only on saved sources",2)
  end
  env.tostring=show
  env.pairs,env.next=ordered_iteration()
  env._G=env
  env.load=function(chunk,name,_,environment)
    return load_text(chunk,name,'t',environment or env)
  end
  environments[env]=copy(env)
  for _,name in ipairs{'load','next','pairs','tostring'} do
    stateful_defaults[env[name]]={env,name}
  end
  return strict(env,show)
end
return M
