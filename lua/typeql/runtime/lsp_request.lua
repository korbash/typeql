-- A disposable request VM. The stable transport retains only the native store.
local M={}
function M.evaluate(message)
  local N=require('typeql.native')
  local session
  local model_inputs
  local ok,result=xpcall(function()
    return N.command(function()
      local S=require('typeql.lsp.session')
      session=S.new(message.overlays)
      local request=message.request;request._session=session
      local operation=message.operation
      local result
      if operation=='prepare' then result=true
      elseif operation=='explorer' then result=require('typeql.explorer').run(session.project(),request.args or {},request)
      else result=require('typeql.lsp.'..operation).evaluate(request) end
      S.flush(session)
      if message.report_model_inputs or require('typeql.runtime.definitions').built then
        model_inputs=N.request{operation='storage',method='registry_inputs',selector=os.getenv('TYPEQL_PROJECT_MODULE') or 'project'}
      end
      return result
    end)
  end,debug.traceback)
  local rebind=not ok and type(result)=='table' and result.typeql_control=='rebind'
  local restart=not ok and tostring(result):find('semantic owner generation changed',1,true)
  local response=ok and {ok=true,result=result,model_built=require('typeql.runtime.definitions').built==true,
    storage=N.request{operation='storage',method='stats'}}
    or {ok=false,error=rebind and 'model binding required' or tostring(result),code=rebind and 'rebind' or restart and 'restart' or nil}
  response.dependencies=require('typeql.json').array()
  response.model_inputs=model_inputs
  local dependencies=session and session.dependencies or {}
  for _,path in ipairs(model_inputs or {}) do dependencies[path]=true end
  for name in pairs(package.loaded) do local path=package.searchpath(name,package.path);if path then dependencies[path]=true end end
  dependencies[N.library]=true
  for path in pairs(dependencies) do response.dependencies[#response.dependencies+1]=path end
  return response
end
return M
