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
