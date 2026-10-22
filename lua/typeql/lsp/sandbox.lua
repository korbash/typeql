-- Capabilities for editor evaluation. SDK internals keep their own environment;
-- drafts, imported project chunks and restored closures share this environment.
local M={}
local base=_G
local getenv=os.getenv
local unpack=table.unpack
function M.enabled() return getenv('TYPEQL_LSP_RESTRICT')=='1' end
local function copy(value) local result={};for k,v in pairs(value) do result[k]=v end;return result end
function M.environment(require_module,values)
  if not M.enabled() then
    values=values or {};values.require=require_module
    return setmetatable(values,{__index=base})
  end
  local env=values or {}
  for _,name in ipairs{'assert','error','ipairs','pairs','next','pcall','xpcall','select','tonumber','tostring','type','rawequal','rawget','rawset','rawlen','setmetatable','getmetatable','print','_VERSION'} do
    if env[name]==nil then env[name]=base[name] end
  end
  for _,name in ipairs{'math','string','table','utf8'} do env[name]=copy(base[name]) end
  env.os={getenv=function(name) return os.getenv(name) end,clock=os.clock,date=os.date,time=os.time,difftime=os.difftime}
  env.io={open=function(path,mode)
    if mode~=nil and mode~='r' and mode~='rb' then error('LSP evaluation permits only reading files; set TYPEQL_LSP_TRUST_PROJECT=1 to enable project IO',2) end
    return io.open(path,mode)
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
  return env
end
function M.allow_module(name,path)
  if not M.enabled() then return end
  if name:match('^typeql%.') or (not path and not ({math=true,string=true,table=true,utf8=true})[name]) then
    error('module is unavailable during restricted LSP evaluation: '..tostring(name),2)
  end
end
function M.run(fn,...)
  if not M.enabled() then return fn(...) end
  local limit=tonumber(getenv('TYPEQL_LSP_INSTRUCTION_LIMIT')) or 20000000
  assert(limit>0 and limit<math.huge,'invalid TYPEQL_LSP_INSTRUCTION_LIMIT')
  local spent=0
  local old,mask,count=debug.gethook()
  debug.sethook(function()
    spent=spent+10000
    if spent>limit then error('LSP evaluation instruction limit exceeded',0) end
  end,'',10000)
  local result=table.pack(xpcall(fn,debug.traceback,...))
  debug.sethook(old,mask,count)
  if not result[1] then error(result[2],0) end
  return unpack(result,2,result.n)
end
return M
