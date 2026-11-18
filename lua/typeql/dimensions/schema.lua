-- Native schema construction. Dimensions and declarations exist before SQL
-- lowering; the row engine is used only to build executable query plans.
local core=require('typeql.dimensions.core')
local S=core.sets
local E=require('typeql.metric')
local C=require('typeql.contract')
local M={}
function M.returns(...)
  assert(select('#',...)>=1,'tq.returns requires a result dimension')
  local dtype,options=...
  if type(options)=='string' then options={doc=options} end
  local spec={};for k,v in pairs(options or {}) do spec[k]=v end
  spec.definition=core.scope.location()
  return C.metric(dtype,spec)
end
function M.dimension(p,spec)
  if not spec.one_of then return require('typeql.runtime.declarations').schema(p,spec) end
  assert(spec.relations==nil and spec.fields==nil,'dimension declarations use metrics')
  assert(not spec.parent,'a dimension parent requires an identity and cannot be combined with one_of')
  if not S.is(spec.one_of[1]) then
    assert(not spec.identity,'literal one_of infers its representation; omit identity')
    assert(not spec.metrics and not spec.relations,'literal one_of does not accept metrics or relations')
    return require("typeql.runtime.declarations").enumeration(p,spec)
  end
  return require("typeql.runtime.declarations").dimension_sum(p,spec)
end
function M.derive(p,spec)
  assert(spec.relations==nil and spec.fields==nil,'derive declarations use metrics')
  local formula=spec.source~=nil or spec.relation~=nil or core.is(spec.metrics)
  if not formula then for _,value in pairs(spec.metrics or {}) do if not C.is_field(value) then formula=true;break end end end
  if not formula then return M.dimension(p,spec) end
  return require('typeql.runtime.declarations').model(p,spec,true)
end
function M.union(values,options)
  return require("typeql.runtime.declarations").union(values,options)
end
function M.unused(dtype,options)
  options=options or {};options.unused=true;return M.returns(dtype,options)
end
--- Create cube rows with named axes, a level metric and named aggregates.
M.cube = require('typeql.native').file_access(function(path, options)
  assert(require('typeql.util').is_plain(options), 'cube expects an options table')
  for name in pairs(options) do
    assert(name=='namespace' or name=='by' or name=='metrics', 'unknown cube option '..tostring(name))
  end
  local ns=require('typeql.namespaces').state(options.namespace)
  assert(ns and ns.name, 'cube requires a publication namespace')
  return require('typeql.runtime.declarations').build_cube(options.by,options.metrics,options.namespace,path)
end)
return M
