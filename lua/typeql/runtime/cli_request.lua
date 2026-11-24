-- Lua SDK specifications execute through the saved owner.
local J=require("typeql.json")
local function new()
require('typeql.runtime.definitions').begin_request()
local tests={}
local suite
local session
local function command_session()
 if not session then
  -- SDK specifications are white-box tests of the runtime itself.
  session=require('typeql.lsp.session').new(true,true)
  local environment=session.environment
  session.environment=function(values)
   values=values or {}
   values.describe=function(name,fn) local old=suite;suite=name;fn();suite=old end
   values.it=function(name,fn) tests[#tests+1]={name=(suite and suite..' / ' or '')..name,fn=fn} end
   return environment(values)
  end
 end
 session.activate()
 return session
end
local function execute(r)
 local active=command_session()
 if r.op=='spec_load' then
  active.module(r.module);local names=J.array();for i,t in ipairs(tests) do names[i]=t.name end;return names
 elseif r.op=='spec_run' then
  local test=tests[r.index]
  assert(test,'unknown specification index')
  local ok,err=xpcall(test.fn,debug.traceback);return {ok=ok,error=not ok and tostring(err) or nil}
 end
 error('unknown bridge operation: '..tostring(r.op))
end
return function(request)
 local ok,result=xpcall(function() return require("typeql.native").command(execute,request) end,debug.traceback)
 return ok and {result=result} or {error=tostring(result),code=require("typeql.native").error_code(result)}
end

end
return {new=new}
