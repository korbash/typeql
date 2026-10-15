-- Source names/paths are Lua metadata; Rust renders the persistent formula.
local J=require('typeql.json')
local ast=require('typeql.ast')
local native=require('typeql.native')
local M={}
function M.labels(ctx)
  if ctx._native_inspection_labels then return ctx._native_inspection_labels end
  local labels={plans=J.object(),runtime=J.object()}
  for plan,entry in pairs(ctx.plans) do labels.plans[tostring(plan.id)]=entry.path end
  for value,path in pairs(ctx.paths) do labels.runtime[tostring(ast.source(value)._runtime)]=path end
  ctx._native_inspection_labels=labels
  return labels
end
return setmetatable(M,{__call=function(_,expression,ctx)
  local id=ast.id(expression)
  local cached=ctx._native_inspection_formulas and ctx._native_inspection_formulas[tostring(id)]
  return cached or native.request{operation='explorer',method='formula',expression=id,labels=M.labels(ctx)}
end})
