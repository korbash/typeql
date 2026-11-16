-- Native schema construction. Dimensions and declarations exist before SQL
-- lowering; the row engine is used only to build executable query plans.
local core=require('typeql.dimensions.core')
local S=core.sets
local E=require('typeql.metric')
local C=require('typeql.contract')
local M={}
local catalogues=setmetatable({},{__mode='k'})
function M.returns(...)
  assert(select('#',...)>=1,'tq.returns requires a result dimension')
  local dtype,options=...
  if type(options)=='string' then options={doc=options} end
  local spec={};for k,v in pairs(options or {}) do spec[k]=v end
  spec.definition=core.scope.location()
  return C.metric(dtype,spec)
end
-- Imports are an explicit interface over the same facts, not new nominal types.
-- Nested lists let regular Lua modules compose reusable metric bundles.
function M.import(d,specification)
  return require("typeql.runtime.declarations").import(d,specification)
end
function M.dimension(p,spec)
  if not spec.one_of then return require('typeql.runtime.declarations').schema(p,spec) end
  assert(spec.relations==nil and spec.fields==nil,'dimension declarations use metrics')
  assert(not spec.parent,'a dimension parent requires an identity and cannot be combined with one_of')
  if not S.is(spec.one_of[1]) then
    assert(not spec.identity,'literal one_of infers its representation; omit identity')
    assert(not spec.metrics and not spec.relations,'literal one_of does not accept metrics or relations')
    return M.import(require("typeql.runtime.declarations").enumeration(p,spec),spec.import)
  end
  return M.import(require("typeql.runtime.declarations").dimension_sum(p,spec),spec.import)
end
function M.derive(p,spec)
  assert(spec.relations==nil and spec.fields==nil,'derive declarations use metrics')
  local formula=spec.source~=nil or spec.relation~=nil or core.is(spec.metrics)
  if not formula then for _,value in pairs(spec.metrics or {}) do if not C.is_field(value) then formula=true;break end end end
  if not formula then return M.dimension(p,spec) end
  return M.import(require('typeql.runtime.declarations').model(p,spec,true),spec.import)
end
function M.catalog(p,spec)
  assert(spec.relations==nil and spec.fields==nil,"catalog declarations use metrics")
  local d=require("typeql.runtime.declarations").catalog(p,spec)
  catalogues[d]={key=spec.key}
  return d
end
function M.catalog_method(d,key)
  local c=catalogues[d];if not c then return nil end
  local native,J=require('typeql.native'),require('typeql.json')
  local function plan() return E.state(core.unwrap(d)).plan.id end
  if key=='value' then return function(_,match,name)
    local value=native.request{operation='finite',method='catalog_value',plan=plan(),key=c.key,value=match,field=name or c.key}
    if value~=J.null then return value end
  end end
  if key=='values' then return function(_,name)
    local values=native.request{operation='finite',method='catalog_values',plan=plan(),field=name or c.key}
    local out={};for _,value in ipairs(values) do if value~=J.null then out[#out+1]=value end end;return out
  end end
  if key=='map' then return function(_,from,to)
    local entries=native.request{operation='finite',method='catalog_map',plan=plan(),from=from,to=to}
    local out={};for _,entry in ipairs(entries) do if entry.value~=J.null then out[entry.key]=entry.value end end;return out
  end end
end
function M.union(values,options)
  return M.import(require("typeql.runtime.declarations").union(values,options),options and options.import)
end
function M.result(description,columns)
  return require('typeql.runtime.declarations').result(description,columns)
end
function M.unused(dtype,options)
  options=options or {};options.unused=true;return M.returns(dtype,options)
end
return M
