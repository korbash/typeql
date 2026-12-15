-- Execute one saved file in its own environment.
local M={}
function M.module(name,path)
  local N=require('typeql.native')
  local definitions=require('typeql.runtime.definitions')
  local declarations=require('typeql.runtime.declarations')
  local sandbox=require('typeql.lsp.sandbox')
  local info=N.request{operation='storage',method='module_get',name=name,path=path}
  definitions.finish_module(name,false)
  if info.error then return nil,info.error end
  local previous_reads=declarations.begin_reads()
  local nominal_scope=declarations.begin_nominals()
  local budget=N.budget_enter()
  local executing=false
  local execution_failure
  local ok,result=xpcall(function()
    local chunk,source=N.project_chunk(path,sandbox.environment())
    if not chunk then error(path..':1: '..source,0) end
    N.observe(path,source)
    N.emit{operation='transport',method='module_executing',name=name,path=path}
    executing=true
    require('typeql.namespaces').begin_file(path)
    local value=definitions.execute_module(chunk,name,path,source,function(err) execution_failure=err end)
    if definitions.forbidden then error(definitions.forbidden,0) end
    if definitions.deferred then return end
    declarations.finish_reads(previous_reads)
    if value==nil then value=true end
    local output,callables=definitions.module_output(value,name,source)
    if not output then output={kind='Literal',value=true};callables=require('typeql.json').object() end
    local captures=definitions.prepare_captures()
    declarations.finish_nominals(nominal_scope)
    declarations.flush()
    declarations.save_captures(captures)
    N.request{operation='storage',method='module_save',name=name,path=path,output=output,
      callables=callables,conservative=info.policy.conservative}
  end,N.capture_failure)
  local exhausted=N.budget_leave(budget)
  if exhausted then
    definitions.deferred=nil;ok=false;result=N.capture_failure(exhausted);execution_failure=nil
  end
  local deferred=definitions.deferred
  if not ok or deferred then
    declarations.cancel_nominals(nominal_scope)
    declarations.discard_pending()
    declarations.cancel_reads(previous_reads)
  end
  if executing then
    local success=ok and not deferred
    N.emit{operation='transport',method='module_finished',name=name,path=path,success=success}
  end
  definitions.finish_module(name,executing and ok and not deferred)
  if deferred then return deferred end
  if not ok then
    local failure_value=execution_failure or result
    local code=N.error_code(failure_value)
    if code and code~='invalid-request' then error(N.error_value(result),0) end
    local cause=N.diagnostic_text(N.error_cause(failure_value))
    if not cause:match('^[^\n]-%.lua:%d+: ') then cause=path..':1: '..cause end
    return nil,cause
  end
end
return M
