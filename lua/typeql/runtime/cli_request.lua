-- Trusted SDK specifications execute through the saved owner. Each CLI handle
-- owns its private specification environment and ordinary Lua module cache.
local J=require('typeql.json')
local N=require('typeql.native')
local base=_G
local function new()
  require('typeql.runtime.definitions').begin_request()
  local tests={}
  local suite
  local env={
    tq=require('typeql'),
    describe=function(name,fn) local old=suite;suite=name;fn();suite=old end,
    it=function(name,fn) tests[#tests+1]={name=(suite and suite..' / ' or '')..name,fn=fn} end,
  }
  local modules,loading,declared={},{},{}
  local function load_spec(name)
    if name=='typeql' or name:match('^typeql%.') then return require(name) end
    if modules[name]~=nil then return modules[name] end
    assert(not loading[name],'cyclic specification module '..name)
    local path=assert(package.searchpath(name,package.path))
    local chunk,source=N.project_chunk(path,env)
    assert(chunk,source)
    N.observe(path,source)
    require('typeql.namespaces').begin_file(path)
    loading[name]=true
    local ok,result=pcall(chunk,name,path)
    loading[name]=nil
    if not ok then error(result,0) end
    if result==nil then result=true end
    modules[name]=result
    return result
  end
  env._G=env
  env.require=load_spec
  for name in pairs(env) do declared[name]=true end
  setmetatable(env,{
    __index=function(_,name)
      if declared[name] then return nil end
      if base[name]~=nil then return base[name] end
      error('undeclared global '..name,2)
    end,
    __newindex=function(self,name,value) declared[name]=true;rawset(self,name,value) end,
  })
  local function execute(r)
    if r.op=='spec_load' then
      load_spec(r.module)
      local names=J.array();for i,t in ipairs(tests) do names[i]=t.name end;return names
    elseif r.op=='spec_run' then
      local test=assert(tests[r.index],'unknown specification index')
      local ok,err=xpcall(test.fn,debug.traceback)
      return {ok=ok,error=not ok and tostring(err) or nil}
    end
    error('unknown bridge operation: '..tostring(r.op))
  end
  return function(request)
    local ok,result=xpcall(function() return N.command(execute,request) end,debug.traceback)
    return ok and {result=result} or {error=tostring(result),code=N.error_code(result)}
  end
end
return {new=new}
