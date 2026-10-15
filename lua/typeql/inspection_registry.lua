-- Public selectors are traversed as data, never evaluated as Lua code.
local D=require('typeql.dimensions.core')
local M={}
function M.resolve(registry,path)
  assert(type(path)=='string' and #path<=1000 and path:match('^[%a_][%w_%.]*$')
    and not path:find('..',1,true) and path:sub(-1)~='.', 'invalid inspection path')
  local parts={};for part in path:gmatch('[^.]+') do parts[#parts+1]=part end
  local roots={base=registry.base,dimensions=registry.dimensions,metrics=registry.metrics,
    tables=registry.tables,queries=registry.queries,types=require("typeql.inspection").builtins()}
  local N=require('typeql.namespaces')
  roots.namespaces=registry.project and N.project(registry.project).spaces or {}
  local value=assert(roots[parts[1]],'unknown inspection root')
  local context={values={registry=registry}}
  local selected={}
  if parts[1]=='namespaces' and parts[2] then selected[#selected+1]=N.get(registry.project,parts[2]) end
  -- Qualified metric links preserve their receiver, e.g. dimensions.User.finance.revenue.
  for i=3,#parts-1 do
    if roots.namespaces[parts[i]] then selected[#selected+1]=roots.namespaces[parts[i]] end
  end
  if #selected>0 then context.values.imports=N.use(selected) end
  return D.scope.with(context,function()
    for i=2,#parts do
      assert(D.is(value) or require('typeql.namespaces').is(value) or (type(value)=='table' and getmetatable(value)==nil),'path cannot be traversed')
      value=assert(value[parts[i]],'unknown dimension or metric '..parts[i])
    end
    assert(D.is(value) or type(value)=='function','path must resolve to a dimension, metric or Lua function')
    return value
  end)
end
return M
