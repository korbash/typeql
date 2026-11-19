local model_reference = require("typeql.model_reference")
local sets = require('typeql.dimensions.set')
local types = require("typeql.types")
local util = require("typeql.util")

local M = {}

local put_state, get_state, maybe_state = util.new_state_store("TypeQL Metric")

local unit_source = { tag = "unit", id = 0 }

local metric_metatable
local expression_metrics={}
local native_metrics={}
local metric_ids=setmetatable({}, {__mode='k'})
function M.begin_request()
  expression_metrics={};native_metrics={};metric_ids=setmetatable({}, {__mode='k'})
end
local function remember_metric(object,state)
  local id=state.native_id
  if not id then return end
  local expression=state.expression and require('typeql.ast').id(state.expression)
  local previous=metric_ids[object]
  if previous then
    if previous.id~=id then native_metrics[previous.id][object]=nil end
    if previous.expression and previous.expression~=expression then expression_metrics[previous.expression][object]=nil end
  end
  metric_ids[object]={id=id,expression=expression}
  local bucket=native_metrics[id] or setmetatable({}, {__mode='k'})
  native_metrics[id]=bucket;bucket[object]=true
  if expression then
    local values=expression_metrics[expression] or setmetatable({}, {__mode='k'})
    expression_metrics[expression]=values;values[object]=true
  end
end
local function native_metric(id)
  local bucket=native_metrics[id]
  if bucket and next(bucket) then return next(bucket) end
  return M.restore(id)
end


local function is_plan(value)
  return type(value) == "table" and value._typeql_plan == true
end


local source_keys=setmetatable({}, {__mode='k'})
local function source_descriptor(source)
  return source and {tag=source.tag,id=is_plan(source) and source.id or nil,key=source.key} or {tag='unit'}
end
local function source_key(source)
  if source==nil then return 'unit' end
  if source_keys[source] then return source_keys[source] end
  local key=require('typeql.native').request{operation='metrics',method='source_key',left=source_descriptor(source)}
  source_keys[source]=key
  return key
end


local function same_source(left,right)
  return require('typeql.native').request{operation='metrics',method='same_source',left=source_descriptor(left),right=source_descriptor(right)}
end

local function new_metric(state,object)
  state.syntax=nil
  state.source=state.source or unit_source
  state.parents=state.parents or {}
  state.shape=state.shape or 'scalar'
  local json=require('typeql.json')
  local sets=require('typeql.dimensions.set')
  local ast=require('typeql.ast')
  local parents=json.array()
  for _,parent in ipairs(state.parents) do local p=maybe_state(parent)
    if p then parents[#parents+1]=p.native_id end
  end
  local returns=state.returns or state.type or types.any
  local scalar_request,preferred=sets.prepare('scalar_result',returns)
  local expression_pins,formula_pins={},{}
  local draft={project_id=state.project and require('typeql.project').state(state.project).native_id,shape=state.shape,name=state.name,doc=state.doc,unique=state.unique==true,parents=parents,ordered_fields=json.array(),
    explicit_returns=state.returns~=nil,nullable=state.nullable,unused=state.unused==true,
    unused_origins=state.unused_origins and json.array(state.unused_origins),
    plan=state.plan and state.plan.id,fields=json.object()}
  local function location(v) return v and {path=v.path,line=v.line} end
  local annotations={is_result=state.is_result==true,definition=location(state.definition),source_definition=location(state.source_definition),
    components=json.array()}
  for i,v in ipairs(state.components or {}) do annotations.components[i]=get_state(v).native_id end
  if state.physical then
    local p=state.physical
    annotations.physical={table=p.table,column=p.column,source_name=p.source_name,unique=p.unique,nullable=p.nullable,grain=p.grain,
      type=p.type and sets.state(p.type).key,semantic_type=p.semantic_type and sets.state(p.semantic_type).key}
  end
  draft.annotations=annotations
  for name,field in pairs(state.field_map or {}) do draft.fields[name]=get_state(field).native_id end
  for i,field in ipairs(state.fields_ordered or {}) do draft.ordered_fields[i]=get_state(field).native_id end
  draft.semantic_fields=json.object()
  for name,field in pairs(state.semantic_fields or {}) do draft.semantic_fields[name]=get_state(field).native_id end
  for _,name in ipairs{'true_refinements','false_refinements'} do
    draft[name]=json.array()
    for i,r in ipairs(state[name] or {}) do draft[name][i]={target=r.target,subtype=sets.state(r.subtype).key,preserve_null=r.preserve_null} end
  end
  local request={operation='metric_create',scalar=scalar_request,builder=state._builder,checks=state._checks,metric=draft}
  local function prepare(force)
    local batch=ast.source_batch()
    request.expression=ast.prepare(state.expression,expression_pins,batch)
    request.formula=ast.prepare(state.formula,formula_pins,batch)
    -- Publish the metric's own source last: equivalent decoded aliases can
    -- carry different Lua revision counters for the same canonical source.
    draft.source=ast.prepare_source(state.source,force,batch)
    request.source_updates=batch.updates
    return batch.entries
  end
  local source_entries=prepare(false)
  local ok,response=pcall(require('typeql.native').request,request)
  if not ok and tostring(response):find('stale source handle',1,true) then
    source_entries=prepare(true)
    ok,response=pcall(require('typeql.native').request,request)
  end
  if not ok then error(response,2) end
  ast.confirm_sources(source_entries)
  local scalar=sets.decode(response.scalar,preferred)
  state.type,state.returns=sets.from_key(scalar.type,scalar),sets.from_key(scalar.returns,scalar)
  state.nullable=nil;state._engine_nullable=scalar.nullable
  state.unused=response.metadata.unused
  state.unused_origins=response.metadata.unused_origins or state.unused_origins
  state.native_id=response.id
  state.expression=response.expression and ast.ref(response.expression.id,response.expression.node,expression_pins)
  state.formula=response.formula and ast.ref(response.formula.id,response.formula.node,formula_pins)
  if response.refinements then
    for _,branch in ipairs{'true','false'} do
      state[branch..'_refinements']={}
      for i,r in ipairs(response.refinements[branch]) do
        state[branch..'_refinements'][i]={target=r.target,subtype=sets.from_key(r.subtype),preserve_null=r.preserve_null}
      end
    end
  end
  state._builder=nil;state._checks=nil
  object = object or setmetatable({}, metric_metatable)
  put_state(object, state)
  remember_metric(object,state)
  return object
end


function M.build(state) return new_metric(state) end

function M.is_metric(value)
  return type(value) == "table" and maybe_state(value) ~= nil
end


function M.state(metric)
  return get_state(metric)
end
function M.raw_reference(project)
  return put_state(setmetatable({},metric_metatable),{project=project,symbolic=true})
end
function M.from_engine(id) return native_metric(id) end
local function metric_links(ids)
  local changed,values={},{}
  local function get(name)
    if changed[name] then return values[name] end
    return ids[name] and native_metric(ids[name]) or nil
  end
  return setmetatable({}, {
    __index=function(_,name) return get(name) end,
    __newindex=function(_,name,value) changed[name]=true;values[name]=value end,
    __len=function()
      local n=0
      while (changed[n+1] and values[n+1]~=nil) or (not changed[n+1] and ids[n+1]~=nil) do n=n+1 end
      return n
    end,
    __pairs=function()
      local names={};for name in pairs(ids) do names[name]=true end
      for name in pairs(changed) do names[name]=values[name]~=nil or nil end
      local name
      return function() name=next(names,name);if name~=nil then return name,get(name) end end
    end,
  })
end
function M.restore(id)
  local bucket=native_metrics[id]
  if bucket and next(bucket) then return next(bucket) end
  local n=require('typeql.native')
  local record=n.request{operation='catalog',method='metric_get',id=id}
  local J=require('typeql.json')
  local S=require('typeql.dimensions.set')
  local A=require('typeql.ast')
  local function present(v) if v~=J.null then return v end end
  local state={native_id=id,shape=record.shape,type=S.from_key(record.type),returns=S.from_key(record.returns),
    parents=metric_links(record.parents),field_map=metric_links(record.fields),fields_ordered=metric_links(record.ordered_fields),semantic_fields=metric_links(record.semantic_fields),_engine_nullable=record.nullable,
    unique=record.unique,unused=record.unused,unused_origins=present(record.unused_origins),name=present(record.name),doc=present(record.doc)}
  local object=setmetatable({},metric_metatable);put_state(object,state);remember_metric(object,state)
  local project=present(record.project_id)
  state.project=project and require('typeql.project').from_engine(project)
  state.expression=present(record.expression) and A.ref(record.expression,nil,{})
  state.formula=present(record.formula) and A.ref(record.formula,nil,{})
  state.plan=present(record.plan) and A.plan(record.plan)
  state.source=A.source_from_id(record.source_id)
  for _,name in ipairs{'true_refinements','false_refinements'} do
    state[name]={};for i,r in ipairs(record[name]) do state[name][i]={target=r.target,subtype=S.from_key(r.subtype),preserve_null=r.preserve_null} end
  end
  local annotations=record.annotations
  for _,name in ipairs{'definition','source_definition','is_result'} do state[name]=present(annotations[name]) end
  state.components=metric_links(annotations.components)
  if present(annotations.physical) then
    local p=annotations.physical;state.physical={}
    for name,v in pairs(p) do state.physical[name]=present(v) end
    for _,name in ipairs{'type','semantic_type'} do state.physical[name]=present(p[name]) and S.from_key(p[name]) end
  end
  if state.plan and state.plan.tag=='model' then model_reference.restore(object,state.type) end
  remember_metric(object,state)
  return object
end

-- Public expressions and query expressions are the same metric handle. Only
-- lexical declaration information lives in the syntax view of its state.
function M.from_expression(expression)
  local objects=expression_metrics[require('typeql.ast').id(expression)]
  return assert(objects and next(objects),'missing metric for Rust grouping expression')
end
function M.compatible_source(left, right)
  return same_source(get_state(left).source, get_state(right).source)
end


function M.is_plan(value)
  return is_plan(value)
end


function M.unit_source()
  return unit_source
end


local function clone(metric, changes)
  local original = get_state(metric)
  local state = {}
  for key, value in pairs(original) do
    state[key] = value
  end
  for key, value in pairs(changes or {}) do
    state[key] = value
  end
  if changes ~= nil and changes.type ~= nil and changes.returns == nil then
    state.returns = nil
    state.nullable = sets.scalar_result(original.returns or original.type).nullable
  end
  return new_metric(state)
end


function M.binary(operator,left,right)
  return require('typeql.runtime.declarations').binary(left,right,operator)
end
function M.negate(value) return require('typeql.runtime.declarations').unary(value,'-') end

metric_metatable = {
  __call = function(value,...) return require('typeql.runtime.declarations').call(value,...) end,
  __index = function(self,key)
    return require('typeql.runtime.declarations').member(self,key)
  end,
  __newindex = function()
    error("TypeQL metrics are immutable; use assign/rename/drop", 2)
  end,
  __tostring = function(self)
    local state = get_state(self)
    if state.symbolic then return '<symbolic metric>' end
    return (state.name or require('typeql.dimensions.set').name(state.type))
      .. "["
      .. source_key(state.source)
      .. "]"
  end,
  __eq = function()
    error("symbolic equality uses :eq(); internal identity uses rawequal()", 2)
  end,
  __lt = function()
    error("symbolic ordering uses :lt()/:gt()", 2)
  end,
  __le = function()
    error("symbolic ordering uses :lte()/:gte()", 2)
  end,
}

local function ensure_metric(value, project, source, expected_type)
  expected_type = model_reference.resolve(expected_type, types) or expected_type
  if M.is_metric(value) then
    local state = get_state(value)
    local anchor=require('typeql.native').request{operation='metrics',method='ensure_source',
      left=source_descriptor(state.source),right=source_descriptor(source),has_expected=source~=nil,expression_tag=state.expression.tag}
    if anchor then return clone(value,{source=source}) end
    return value
  end

  local literal_type = types.for_literal(value)
local check={method='ensure_literal',is_null=value==nil,
    left={dtype=sets.state(literal_type).key,name=sets.name(literal_type)},right=expected_type and {dtype=sets.state(expected_type).key,name=sets.name(expected_type)}}
  local value_type = expected_type or require('typeql.dimensions.set').literal(value, literal_type)
  return new_metric {
    project = project,
    shape = "scalar",
    type = value_type,
    nullable = value == nil,
    source = source or unit_source,
    expression = value == nil
      and { tag = "null" }
      or { tag = "literal", value = value },
    formula = value == nil
      and { tag = "null" }
      or { tag = "literal", value = value },
    literal = true,
    _checks={check},
  }
end


function M.literal(project, value, source, expected_type)
  return ensure_metric(value, project, source, expected_type)
end


-- Public frontend operations provide checked result types to the SQL IR.
function M.anchor(value, receiver)
  local state=get_state(receiver)
  return clone(ensure_metric(value,state.project,state.source),{project=state.project})
end

function M.scalar_call(value, name, returns, arguments)
  return require('typeql.runtime.declarations').builtin(value,'call',arguments or {},{call=name,returns=returns})
end

return M
