-- Model code runs in a sandbox (semantics §3.3). It sees the pure parts of the
-- standard library and `tq`; there is no `io` or `os`. Every module receives its
-- own copies of those tables, so a change made by one module, including rawset,
-- is invisible to other modules, to later rebuilds and to the SDK itself, which
-- keeps its own references. Trusted SDK specifications keep the process globals.
local M={}
local base=_G
local getenv=os.getenv
local prefix=string.sub
local load_text=load
function M.enabled() return getenv('TYPEQL_LSP_RESTRICT')=='1' end
local function copy(value) local result={};for k,v in pairs(value) do result[k]=v end;return result end
local pure_libraries={'string','table','math','utf8','coroutine'}
local pure_library={};for _,name in ipairs(pure_libraries) do pure_library[name]=true end
local base_functions={'assert','error','pcall','xpcall','ipairs','pairs','next','select','tonumber','tostring','type',
  'rawequal','rawget','rawset','rawlen','setmetatable','print','collectgarbage','_VERSION'}
-- Model code reaches the SDK only through its public modules. Debug and package
-- tables would expose SDK upvalues, loaded internals and the native host; io and
-- os are external inputs and effects.
local model_hidden={debug=true,package=true,io=true,os=true,_G=true}
function M.model_module(name)
  if model_hidden[name] or (prefix(name,1,7)=='typeql.' and name~='typeql.json') then
    local where=require('typeql.dimensions.scope').location()
    error(where.path..':'..where.line..': module is unavailable to model code: '..name,0)
  end
end
-- A module result depends only on saved sources (semantics §3.3): random
-- numbers, heap statistics and object addresses are not inputs.
local function unavailable(name)
  return function() error(name..' is unavailable to model code: a module result depends only on saved sources',2) end
end
local raw_tostring,raw_format,raw_type,raw_getmetatable,raw_get,find=tostring,string.format,type,debug.getmetatable,rawget,string.find
local addressed={table=true,['function']=true,thread=true,userdata=true}
-- An object without __tostring or __name is labelled by the order in which
-- the module first shows it, never by its address.
local function ordinal_tostring()
  local labels=setmetatable({},{__mode='k'})
  local ordinals=setmetatable({},{__mode='k'})
  local count=0
  local function ordinal(value)
    local number=ordinals[value]
    if not number then count=count+1;number=count;ordinals[value]=number end
    return number
  end
  return function(...)
    local value=...
    local kind=raw_type(value)
    if select('#',...)==0 or not addressed[kind] then return raw_tostring(...) end
    local metatable=raw_getmetatable(value)
    if raw_type(metatable)=='table' and (raw_get(metatable,'__tostring')~=nil or raw_get(metatable,'__name')~=nil) then
      return raw_tostring(value)
    end
    local label=labels[value]
    if not label then label=kind..': #'..ordinal(value);labels[value]=label end
    return label
  end,ordinal
end
-- Lua orders string keys by a hash seeded per process and object keys by
-- address. Model code iterates keys in a fixed order instead: numbers, then
-- strings, then false and true, each ascending, then other values in the
-- order the module first shows or iterates them (semantics §3.3).
local raw_next,raw_pairs,raw_sort=next,pairs,table.sort
local key_rank={number=1,string=2,boolean=3}
local function key_order(ordinal)
  return function(a,b)
    local ra,rb=key_rank[raw_type(a)] or 4,key_rank[raw_type(b)] or 4
    if ra~=rb then return ra<rb end
    if ra==1 or ra==2 then return a<b end
    if ra==3 then return a==false and b==true end
    return ordinal(a)<ordinal(b)
  end
end
local function ordered_iteration(ordinal)
  local before=key_order(ordinal)
  local function keys(t)
    local list,key={},raw_next(t)
    while key~=nil do list[#list+1]=key;key=raw_next(t,key) end
    raw_sort(list,before)
    return list
  end
  local function custom(t)
    local metatable=raw_getmetatable(t)
    return raw_type(t)~='table' or (raw_type(metatable)=='table' and raw_get(metatable,'__pairs')~=nil)
  end
  local function pairs(t)
    if custom(t) then return raw_pairs(t) end
    local list,i=keys(t),0
    return function()
      while true do
        i=i+1
        local key=list[i]
        if key==nil then return nil end
        local value=raw_get(t,key)
        if value~=nil then return key,value end
      end
    end,t,nil
  end
  -- The smallest key after `key`, in the same order as pairs.
  local function next(t,key)
    if raw_type(t)~='table' then return raw_next(t,key) end
    if key~=nil and raw_get(t,key)==nil then return raw_next(t,key) end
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
local function deterministic_format(text,...)
  if raw_type(text)=='string' and find(text,'%%[-+ #0]*%d*%.?%d*p') then
    error("string.format('%p') is unavailable to model code: a module result depends only on saved sources",2)
  end
  return raw_format(text,...)
end
-- Strings index the process string table: `('%p'):format(t)` is covered too.
string.format=deterministic_format
local function strict(env,standards)
  local declared={}
  for name in pairs(env) do declared[name]=true end
  return setmetatable(env,{
    __index=function(_,name)
      if declared[name] then return nil end
      if standards and standards[name]~=nil then return standards[name] end
      error('undeclared global '..tostring(name),2)
    end,
    __newindex=function(self,name,value) declared[name]=true;rawset(self,name,value) end,
  })
end
-- Fresh public modules for one model module: a frozen `tq` and a copy of the
-- JSON helpers. The SDK keeps the originals in package.loaded.
local function public_modules()
  local modules={}
  return function(name)
    local value=modules[name]
    if value==nil then
      if name=='typeql' then value=require('typeql.api')()
      else value=copy(require('typeql.json')) end
      modules[name]=value
    end
    return value
  end
end
function M.environment(require_module,values,trusted)
  local env=values or {}
  if trusted then
    env.require=require_module;env._G=env
    return strict(env,base)
  end
  for _,name in ipairs(base_functions) do
    if env[name]==nil then env[name]=base[name] end
  end
  local libraries={}
  for _,name in ipairs(pure_libraries) do libraries[name]=copy(base[name]);env[name]=libraries[name] end
  libraries.math.random=unavailable('math.random')
  libraries.math.randomseed=unavailable('math.randomseed')
  libraries.string.format=deterministic_format
  -- A full collection changes no result; options that report heap state do.
  local raw_collect=base.collectgarbage
  env.collectgarbage=function(option)
    if option==nil or option=='collect' then raw_collect('collect');return 0 end
    error("collectgarbage('"..tostring(option).."') is unavailable to model code: a module result depends only on saved sources",2)
  end
  local ordinal
  env.tostring,ordinal=ordinal_tostring()
  env.pairs,env.next=ordered_iteration(ordinal)
  local public=public_modules()
  env.require=function(name)
    if pure_library[name] then return libraries[name] end
    if name=='typeql' or name=='typeql.json' then
      require_module(name)
      return public(name)
    end
    return require_module(name)
  end
  env._G=env
  env.load=function(chunk,name,_,environment)
    return load_text(chunk,name,'t',environment or env)
  end
  return strict(env)
end
function M.allow_module(name,path)
  if not M.enabled() then return end
  assert(type(name)=='string','module name must be a string')
  if prefix(name,1,7)=='typeql.' or (not path and not pure_library[name]) then
    error('module is unavailable during restricted LSP evaluation: '..tostring(name),2)
  end
end
return M
