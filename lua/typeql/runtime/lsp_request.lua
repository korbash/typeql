-- Request-local views over the native store and live module implementations.
local M={}
local cli_handles={}
function M.evaluate(message)
  local N=require('typeql.native')
  if message.builder and message.operation=='reference_stats' then
    require('typeql.runtime.definitions').begin_request()
    return {ok=true,result=require('typeql.runtime.definitions').reference_stats()}
  end
  if message.builder and message.operation=='forget_module' then
    require('typeql.runtime.definitions').finish_module(message.request.name,false)
    return {ok=true,result=true}
  end
  if message.operation=='cli' then
    local packet=message.request;local token=assert(packet.client,'missing CLI transport')
    if packet.close then
      cli_handles[token]=nil
      -- Cleanup only applies to definitions already loaded by this worker.
      local definitions=package.loaded['typeql.runtime.definitions'];if definitions then definitions.end_request() end
      return {ok=true,result=true}
    end
    local execute=cli_handles[token]
    if not execute then execute=require('typeql.runtime.cli_request').new();cli_handles[token]=execute end
    local response=execute(packet.request)
    return response.error and {ok=false,error=response.error,code=response.code} or {ok=true,result=response.result}
  end
  require('typeql.runtime.definitions').begin_request()
  local deferred,module_failure
  local ok,result=xpcall(function()
    local operation=message.operation
    local execute=function() return N.command(function()
      if operation~='module' or not message.builder then error('unknown saved operation: '..tostring(operation)) end
      local request=message.request
      deferred,module_failure=require('typeql.lsp.session').module(request.name,request.path)
      return true
    end) end
    if message.builder and operation=='module' then
      return N.construction_scope(execute)
    end
    return execute()
  end,N.capture_failure)
  local stats=ok and N.request{operation='storage',method='stats'}
  local response=ok and {ok=true,result=result,constructors_executed=require('typeql.runtime.definitions').executed_constructors or 0,constructor_memo_hits=require('typeql.runtime.definitions').constructor_memo_hits or 0,
    storage=stats}
    or {ok=false,error=N.diagnostic_text(tostring(result)),cause=N.diagnostic_text(N.error_cause(result)),code=N.error_code(result)}
  response.deferred=deferred
  response.module_failure=module_failure
  require('typeql.runtime.declarations').finish_unit()
  require('typeql.namespaces').begin_request()
  require('typeql.runtime.definitions').end_request()
  return response
end
return M
