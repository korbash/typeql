-- Capabilities for editor evaluation. SDK internals keep their own environment;
-- drafts, imported project chunks and restored closures share this environment.
local M={}
local base=_G
local host=require('typeql._host')
local getenv=os.getenv
local prefix=string.sub
function M.enabled() return getenv('TYPEQL_LSP_RESTRICT')=='1' end
local function copy(value) local result={};for k,v in pairs(value) do result[k]=v end;return result end
local code_os,code_io=copy(os),copy(io)
code_os.getenv=host.code_getenv
code_io.open=host.code_open
code_io.lines=host.code_lines
function M.standard_module(name)
  if M.enabled() and ({math=true,string=true,table=true,utf8=true})[name] then return copy(base[name]) end
  if not M.enabled() then
    if name=='os' then return code_os end
    if name=='io' then return code_io end
  end
end
-- Model code reaches the SDK only through its public modules. Debug and package
-- tables would expose SDK upvalues, loaded internals and the native host.
local model_hidden={debug=true,package=true}
local model_standards=setmetatable({}, {__index=function(_,name)
  if not model_hidden[name] then return base[name] end
end})
function M.model_module(name)
  if model_hidden[name] or name=='_G' or (prefix(name,1,7)=='typeql.' and name~='typeql.json') then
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
-- Trusted SDK specifications keep the process globals; model code gets only text
-- chunks whose default environment is the model environment.
function M.environment(require_module,values,trusted)
  if not M.enabled() then
    values=values or {};values.require=require_module;values._G=values
    values.os=values.os or code_os;values.io=values.io or code_io
    if trusted then
      values.loadfile=values.loadfile or host.code_loadfile
      values.dofile=values.dofile or host.code_dofile
      return strict(values,base)
    end
    values.load=function(chunk,name,_,environment)
      if environment==nil then environment=values end
      return load(chunk,name,'t',environment)
    end
    values.loadfile=function(path,_,environment)
      if environment==nil then environment=values end
      return host.code_loadfile(path,'t',environment)
    end
    values.dofile=function(path)
      local chunk,message=values.loadfile(path)
      if not chunk then error(message,2) end
      return chunk()
    end
    return strict(values,model_standards)
  end
  local env=values or {}
  for _,name in ipairs{'assert','error','pcall','xpcall','ipairs','pairs','next','select','tonumber','tostring','type','rawequal','rawget','rawset','rawlen','setmetatable','print','_VERSION'} do
    if env[name]==nil then env[name]=base[name] end
  end
  for _,name in ipairs{'math','string','table','utf8'} do env[name]=copy(base[name]) end
  env.os={getenv=host.code_getenv,clock=os.clock,date=os.date,time=os.time,difftime=os.difftime}
  env.io={open=function(path,mode)
    if mode~=nil and mode~='r' and mode~='rb' then error('LSP evaluation permits only reading files; set TYPEQL_LSP_TRUST_PROJECT=1 to enable project IO',2) end
    return host.code_open(path,mode)
  end}
  env.require=require_module
  env._G=env
  env.load=function(source,name,mode,environment)
    assert(type(source)=='string','LSP load requires text')
    assert(mode==nil or mode=='t','LSP cannot load bytecode')
    return load(source,name,'t',environment or env)
  end
  env.loadfile=function(path,mode,environment)
    local file,failure=env.io.open(path,'rb');if not file then return nil,failure end
    local source=file:read('*a');file:close()
    return env.load(source,'@'..path,mode,environment)
  end
  env.dofile=function(path) return assert(env.loadfile(path))() end
  return strict(env)
end
function M.allow_module(name,path)
  if not M.enabled() then return end
  assert(type(name)=='string','module name must be a string')
  if prefix(name,1,7)=='typeql.' or (not path and not ({math=true,string=true,table=true,utf8=true})[name]) then
    error('module is unavailable during restricted LSP evaluation: '..tostring(name),2)
  end
end
return M
