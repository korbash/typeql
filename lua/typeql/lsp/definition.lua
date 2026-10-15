local hover=require('typeql.lsp.hover')
local inspection=require('typeql.inspection')
local json=require('typeql.json')
local paths=require('typeql.paths')
local M={}
function M.evaluate(request)
  request._no_preview=true
  local value=hover.target(request)
  if not value then return json.null end
  local d=inspection.definition(value)
  if not d or not d.path or not d.line or d.line<1 then return json.null end
  local uri=paths.to_uri(d.path)
  local position={line=d.line-1,character=d.column or 0}
  return {uri=uri,range={start=position,['end']=position}}
end
return M
