-- Native schema construction. Dimensions and declarations exist before SQL
-- lowering; the row engine is used only to build executable query plans.
local core=require('typeql.dimensions.core')
local S=core.sets
local E=require('typeql.metric')
local F=require('typeql.fields')
local C=require('typeql.contract')
local refs=require('typeql.model_reference')
local M={}
local catalogues=setmetatable({},{__mode='k'})
local serial=0
function M.returns(dtype,options)
  if type(options)=='string' then options={doc=options} end
  local spec={};for k,v in pairs(options or {}) do spec[k]=v end
  spec.definition=core.scope.location()
  return C.metric(dtype,spec)
end
local function sorted(map)
  local names={};for name in pairs(map) do names[#names+1]=name end;table.sort(names);return names
end
local function declarations(p,d,row,identity,previous,hints,reuse,local_metrics)
  local inherited={}
  for _,decl in ipairs(previous and core.state(previous).catalog or {}) do
    if core.is_expr(decl) then inherited[core.state(decl).name]=decl end
  end
  local catalog={d}
  local entries={}
  for _,field in ipairs(E.state(row).fields_ordered) do entries[E.state(field).name]=field end
  for name,field in pairs(E.state(row).semantic_fields or {}) do entries[name]=field end
  for _,name in ipairs(sorted(entries)) do
    local field=entries[name]
    local f=E.state(field)
    local existing=(reuse or {})[name] or inherited[name]
    if existing and not (reuse and reuse[name]) and core.state(existing).doc~=f.doc then existing=nil end
    catalog[#catalog+1]=existing or core.attach_declaration(p,d,name,(hints and hints[name]) or (f.returns and f.returns) or S.any,field,
      {identity=name==identity,unique=f.unique,doc=f.doc,formula=(E.state(row).semantic_fields or {})[name]~=nil,result_local=local_metrics})
  end
  core.catalog(d,catalog)
  return d
end
function M.inferred(row,name,dtype,previous,hints,local_metrics,reuse)
  if not E.is_metric(row) then return row end
  local s=E.state(row)
  if s.shape~='row' then return core.wrap(row) end
  serial=serial+1
  local grouping=core.group_domain(s.plan or s.source)
  if grouping and s.source and s.source.tag=='group' then
    for _,field in ipairs(s.fields_ordered or {}) do
      local f=E.state(field)
      local index=(s.source.key_names or {})[f.name] or tonumber(f.name:match('^_(%d+)$'))
      if index then
        local key=s.source.dimensions[index]
        assert(key and E.expression_key(f.expression)==E.expression_key(E.state(key).expression),
          'group key conflicts with result field '..f.name)
      end
    end
  end
  dtype=dtype or grouping
  local d=dtype and S.alias(dtype,name or S.name(dtype),core.scope.location()) or S.base(name or s.name or ('Result'..serial),{definition=core.scope.location(),description=s.doc})
  S.state(d).description=s.doc or S.state(d).description
  if not dtype and s.plan then
    if core.source_dimension(row) then row=E.fact_dimension(row,S.state(d).key)
    else
      s.plan.fact_domain=S.state(d).key
      require('typeql.ast').update_plan(s.plan)
    end
  end
  core.attach_source(s.project,d,row)
  declarations(s.project,d,row,nil,previous,hints,reuse,grouping~=nil or local_metrics)
  if previous then
    core.state(d).declared_parent=core.state(previous).declared_parent
    core.state(d).masked_fields=core.state(previous).masked_fields
    if core.state(previous).imported_fields then
      local imported={}
      for _,field in ipairs(s.fields_ordered) do imported[E.state(field).name]=true end
      core.state(d).imported_fields=imported
    end
  end
  if grouping then
    core.state(d).group_result=true
  end
  if grouping or local_metrics then
    -- Query results and row views can expose different metrics on the same facts.
    -- Their inferred fields belong to that interface, not every such fact.
    local inherited={}
    for decl in pairs(previous and core.state(previous).catalog_members or {}) do inherited[decl]=true end
    for _,decl in pairs(reuse or {}) do inherited[decl]=true end
    for _,decl in ipairs(core.state(d).catalog) do
      if core.is_expr(decl) and not inherited[decl] then core.state(decl).result_local=true end
    end
  end
  return core.row_fields(d)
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
  if spec.relation then
    local d=spec.relation
    return M.import(M.inferred(core.backing(d):named(spec.name),spec.name),spec.import)
  end
  local metrics=spec.metrics
  if core.is(metrics) then
    return M.import(M.inferred(core.unwrap(metrics):named(spec.name,spec.doc),spec.name),spec.import)
  end
  local any_formula=spec.source~=nil
  for _,value in pairs(metrics or {}) do if not C.is_field(value) then any_formula=true end end
  if not any_formula then return M.dimension(p,spec) end
  local converted={}
  for name,value in pairs(metrics or {}) do
    converted[name]=C.is_field(value) and value or core.unwrap(core.expression(value))
  end
  return M.import(M.inferred(E.model(p,{name=spec.name,metrics=converted,doc=spec.doc,
    source=spec.source and core.unwrap(spec.source)}),spec.name),spec.import)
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
