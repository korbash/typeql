-- Request-local views over the native store and live module implementations.
local M={}
local cli_handles={}
function M.evaluate(message)
  local N=require('typeql.native')
  if message.operation=='cli' then
    local packet=message.request;local token=assert(packet.client,'missing CLI transport')
    if packet.close then
      cli_handles[token]=nil
      -- Cleanup must not import the SDK into a fresh worker after failure:
      -- imports can observe files and open an implicit semantic command.
      local definitions=package.loaded['typeql.runtime.definitions'];if definitions then definitions.end_request() end
      local session=package.loaded['typeql.lsp.session'];if session then session.finish() end
      return {ok=true,result=true}
    end
    local execute=cli_handles[token]
    if not execute then execute=require('typeql.runtime.cli_request').new();cli_handles[token]=execute end
    local response=execute(packet.request)
    return response.error and {ok=false,error=response.error,code=response.code} or {ok=true,result=response.result}
  end
  require('typeql.runtime.definitions').begin_request()
  local session
  local model_inputs
  local inputs,cacheable,work
  local ok,result=xpcall(function()
    local operation=message.operation
    local execute=function() return N.command(function()
      if message.operation=='model' then work=N.request{operation='storage',method='stale_work'} end
      local S=require('typeql.lsp.session')
      session=S.new(message.module_failures,message.retry_modules,not message.builder)
      session.builder=message.builder
      local request=message.request;request._session=session
      local operation=message.operation
      local result
      if operation=='prepare' then result=true
      elseif operation=='module_work' then result=N.request{operation='storage',method='module_work',modules=request.modules,roots=request.roots,exclude=request.exclude,project=request.project}
      elseif operation=='module_error' then result=N.request{operation='module_graph',method='module_failure',name=request.name,path=request.path,message=request.message,code=request.code}
      elseif operation=='module' then
        local run=function() return session.module(request.name) end
        N.model_factory(run,false)
        result=true
      elseif operation=='model' then N.request{operation='storage',method='check_dirty'};session.project(message.fresh_factory);result=true
      elseif operation=='recalculate' then
        if type(request.application.document)=='string' then session.document(request.application.document) else session.project() end
        N.request{operation='storage',method='check_dirty',roots=nil}
        N.request{operation='storage',method='recipe_enter',id=request.application.id}
        require('typeql.runtime.definitions').recalculate(request.application);result=true
      elseif operation=='calculation_error' then result=N.request{operation='storage',method='work_error',id=request.id,message=request.message,inputs=request.inputs}
      elseif operation=='diagnostic' then
        session.document(request.uri);result=require('typeql.json').array()
        local path=require('typeql.paths').from_uri(request.uri)
        local syntax=N.request{operation='storage',method='syntax_state',path=path}
        for _,failure in ipairs(syntax.errors or {}) do
          local position={line=math.max(0,failure.line-1),character=0}
          result[#result+1]={range={start=position,['end']=position},severity=1,source='TypeQL',message=failure.message}
        end
        for _,failure in ipairs(N.request{operation='module_graph',method='diagnostics',path=path,all=true}) do
          local position={line=math.max(0,(failure.line or 1)-1),character=0}
          result[#result+1]={range={start=position,['end']=position},severity=1,source='TypeQL',message=failure.message}
        end
        for _,failure in ipairs(N.request{operation='storage',method='work_errors'}) do
          if failure.path==path or session.dependencies[failure.path] then
            local position={line=failure.path==path and math.max(0,(failure.line or 1)-1) or 0,character=0}
            result[#result+1]={range={start=position,['end']=position},severity=1,source='TypeQL',message=failure.message}
          end
        end
      elseif operation=='explorer' then result=require('typeql.explorer').run(session.project(),request.args or {},request)
      else result=require('typeql.lsp.'..operation).evaluate(request) end
      -- A request can add declarations to the restored project. Publish that
      -- graph first so scopes reference its current registry IDs; publishing
      -- it afterward would immediately invalidate the scopes just captured.
      require('typeql.runtime.definitions').flush()
      S.flush(session)
      if operation=='diagnostic' then
        local pending=N.request{operation='storage',method='stale_work'}
        local path=require('typeql.paths').from_uri(request.uri)
        work={applications={},cycles={}}
        for _,application in ipairs(pending.applications) do
          if application.path==path or session.dependencies[application.path] then
            application.document=request.uri;work.applications[#work.applications+1]=application
          end
        end
        for _,id in ipairs(pending.cycles) do
          local location=pending.paths[tostring(id)]
          if location==path or session.dependencies[location] then work.cycles[#work.cycles+1]=id end
        end
      end
      if message.report_model_inputs or require('typeql.runtime.definitions').built then
        model_inputs=N.request{operation='storage',method='registry_inputs',selector=os.getenv('TYPEQL_PROJECT_MODULE') or 'project'}
      end
      inputs=N.request{operation='storage',method='input_versions'}
      cacheable=true
      if operation=='model' then
        -- Publication follows the completed native graph, including captures
        -- created by a fresh factory. The atomic saved writer settles it.
        N.request{operation='storage',method='check_dirty'}
        work=N.request{operation='storage',method='stale_work'}
      end
      return result
    end) end
    if message.builder and (operation=='model' or operation=='recalculate' or operation=='module' and message.request.model) then
      return N.construction_scope(execute)
    end
    return execute()
  end,debug.traceback)
  local stats=ok and N.request{operation='storage',method='stats'}
  local response=ok and {ok=true,result=result,inputs=inputs,cacheable=cacheable,model_built=require('typeql.runtime.definitions').built==true,recipes_executed=require('typeql.runtime.definitions').executed_recipes or 0,constructors_executed=require('typeql.runtime.definitions').executed_constructors or 0,constructor_memo_hits=require('typeql.runtime.definitions').constructor_memo_hits or 0,factory_fallback=require('typeql.runtime.definitions').factory_fallback,
    storage=stats}
    or {ok=false,error=tostring(result),code=not ok and require('typeql.native').error_code(result) or nil}
  response.dependencies=require('typeql.json').array()
  response.work=work
  response.module_events=session and session.module_events
  response.model_inputs=model_inputs
  local dependencies=session and session.dependencies or {}
  for _,path in ipairs(model_inputs or {}) do dependencies[path]=true end
  for name in pairs(package.loaded) do local path=package.searchpath(name,package.path);if path then dependencies[path]=true end end
  dependencies[N.library]=true
  for path in pairs(dependencies) do response.dependencies[#response.dependencies+1]=path end
  require('typeql.runtime.definitions').end_request();require('typeql.lsp.session').finish()
  return response
end
return M
