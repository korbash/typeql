local fields_module = require("typeql.fields")
local contract = require("typeql.contract")
local model_reference = require("typeql.model_reference")
local result_type = require("typeql.result_type")
local types = require("typeql.types")
local util = require("typeql.util")

local M = {}

local put_state, get_state, maybe_state = util.new_state_store("TypeQL Metric")

local unit_source = { tag = "unit", id = 0 }

local metric_metatable
local namespace_metatable
local core_methods = {}
local expression_metrics={}
local native_metrics={}
local metric_ids=setmetatable({}, {__mode='k'})
function M.begin_request()
  expression_metrics={};native_metrics={};metric_ids=setmetatable({}, {__mode='k'})
end
local function remember_metric(object,state)
  local id=state.native_id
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


local function new_plan(spec)
  local parent=spec.input or spec.left or spec.right or spec.branches and spec.branches[1]
  spec._project_id=spec._project_id or parent and parent._project_id
  for _, definition in ipairs(spec.schema or {}) do
    local scalar = result_type.scalar(
      definition.returns or definition.type,
      definition.nullable == true
    )
    definition.type = scalar.type
    definition.returns = scalar.returns
    -- Storage/conformance code still consumes this derived projection. The
    -- canonical semantic result is `returns`.
    definition.nullable = scalar.nullable
  end
  spec._typeql_plan = true
  spec._version=1
  require('typeql.ast').update_plan(spec)
  return spec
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


local function plan_from_source(source)
  if is_plan(source) then
    return source
  elseif source ~= nil and source.tag == "group" then
    return plan_from_source(source.input)
  end
  return nil
end


local function same_source(left,right)
  return require('typeql.native').request{operation='metrics',method='same_source',left=source_descriptor(left),right=source_descriptor(right)}
end

local scalar_packets=setmetatable({}, {__mode='k'})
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
  local packet=scalar_packets[returns]
  local scalar_request,preferred
  if packet then scalar_request,preferred=packet.request,packet.preferred
  else
    scalar_request,preferred=sets.prepare('scalar_result',returns)
    if #scalar_request.nodes==0 then scalar_packets[returns]={request=scalar_request,preferred=preferred} end
  end
  local expression_pins,formula_pins={},{}
  local draft={project_id=state.project and require('typeql.project').state(state.project).native_id,shape=state.shape,name=state.name,doc=state.doc,unique=state.unique==true,parents=parents,ordered_fields=json.array(),
    explicit_returns=state.returns~=nil,nullable=state.nullable,unused=state.unused==true,
    unused_origins=state.unused_origins and json.array(state.unused_origins),
    plan=state.plan and state.plan.id,fields=json.object()}
  local function location(v) return v and {path=v.path,line=v.line} end
  local annotations={is_result=state.is_result==true,definition=location(state.definition),source_definition=location(state.source_definition),
    materialization_definition=location(state.materialization_definition),materialization=state.materialization,
    materialization_origin=state.materialization_origin and get_state(state.materialization_origin).native_id,components=json.array()}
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

function M.materialize(response,state,preferred)
  if response.existing then return native_metric(response.existing) end
  local sets=require('typeql.dimensions.set')
  local ast=require('typeql.ast')
  if response.parents then
    state.parents={}
    for i,id in ipairs(response.parents) do state.parents[i]=native_metric(id) end
  end
  local scalar=sets.decode(response.scalar,preferred)
  state.type,state.returns=sets.from_key(scalar.type,scalar),sets.from_key(scalar.returns,scalar)
  state.shape=response.shape or 'scalar';state._engine_nullable=scalar.nullable
  state.unused=response.metadata.unused;state.unused_origins=response.metadata.unused_origins
  state.native_id=response.id
  state.expression=response.expression and ast.ref(response.expression.id,response.expression.node,state.parents or {})
  state.formula=response.formula and ast.ref(response.formula.id,response.formula.node,state.parents or {})
  local object=setmetatable({},metric_metatable);put_state(object,state)
  remember_metric(object,state)
  return object
end

function M.is_metric(value)
  return type(value) == "table" and maybe_state(value) ~= nil
end


function M.state(metric)
  return get_state(metric)
end
function M.source_from_engine(id) return get_state(native_metric(id)).source end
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
  for _,name in ipairs{'definition','source_definition','materialization_definition','materialization','is_result'} do state[name]=present(annotations[name]) end
  if present(annotations.materialization_origin) then state.materialization_origin=native_metric(annotations.materialization_origin) end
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
function M.syntax(value) local state=maybe_state(value);return state and state.syntax end
function M.from_expression(expression)
  local objects=expression_metrics[require('typeql.ast').id(expression)]
  return assert(objects and next(objects),'missing metric for Rust grouping expression')
end
function M.attach_syntax(value, spec)
  local state={}
  if spec.value then for k,v in pairs(get_state(spec.value)) do state[k]=v end end
  state.project=spec.project or state.project
  if not state.returns then
    local scalar=result_type.scalar(spec.type)
    state.type,state.returns,state._engine_nullable=scalar.type,scalar.returns,scalar.nullable
  end
  state.declared_returns=spec.type
  local syntax={}
  for k,v in pairs(spec) do if k~='value' and k~='type' and k~='project' and k~='source' then syntax[k]=v end end
  state.syntax_source=spec.source
  state.syntax=setmetatable({}, {__index=function(_,key)
    if key=='value' then return value end
    if key=='type' then return state.declared_returns or state.returns end
    if key=='project' then return state.project end
    if key=='source' then return state.syntax_source end
    return syntax[key]
  end,__newindex=function(_,key,item)
    if key=='type' then state.declared_returns=item
    elseif key=='source' then state.syntax_source=item
    elseif key=='project' then state.project=item
    elseif key=='value' then
      for name,field in pairs(get_state(item)) do
        if name~='syntax' and name~='declared_returns' and name~='syntax_source' then state[name]=field end
      end
      remember_metric(value,state)
    else syntax[key]=item end
  end,__pairs=function()
    local out={value=value,type=state.declared_returns or state.returns,project=state.project,source=state.syntax_source}
    for k,v in pairs(syntax) do out[k]=v end
    return pairs(out)
  end})
  remember_metric(value,state)
  return put_state(value,state)
end



function M.type_of(metric)
  return get_state(metric).returns
end


function M.source_of(metric)
  return get_state(metric).source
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


local expression_keys=setmetatable({}, {__mode='k'})
local function expression_key(expression)
  if expression==nil then return 'nil' end
  if expression_keys[expression] then return expression_keys[expression] end
  local graph=require('typeql.graph').snapshot(nil,{expressions={expression},shallow_plans=true,skip_grouping=true})
  local result=require('typeql.native').request{operation='expressions',method='key',graph=graph}
  expression_keys[expression]=result.values[1]
  return result.values[1]
end


function M.expression_key(metric_or_expression)
  if M.is_metric(metric_or_expression) then
    return expression_key(get_state(metric_or_expression).expression)
  end
  return expression_key(metric_or_expression)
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
    state.nullable = result_type.is_nullable(original.returns or original.type)
  end
  return new_metric(state)
end


local bindings
local function operation_bindings(value)
  local state=get_state(value)
  local names=require('typeql.native').request{operation='operations',shape=state.shape,
    groups=types.capabilities(state.type)}
  local result={}
  for _,name in ipairs(names) do if bindings[name] then result[#result+1]=bindings[name] end end
  return result
end
local function operation(value,name)
  for _,item in ipairs(operation_bindings(value)) do
    local fn=item.methods[name]
    if fn then return fn end
  end
end
function M.operation(value,name) return operation(value,name) end
function M.invoke(value,name,...) return assert(operation(value,name),'unknown operation '..name)(value,...) end
function M.binary(operator,left,right)
  local fn=assert(metric_metatable[({['+']='__add',['-']='__sub',['*']='__mul',['/']='__div',['..']='__concat'})[operator]])
  return fn(left,right)
end
function M.negate(value) return metric_metatable.__unm(value) end

local relation_marker = {}


function M.relation(target, options)
  if not M.is_metric(target) then
    error("tq.relation expects a TypeQL metric", 2)
  end
  options = options or {}
  if type(options) ~= "table" then
    error("tq.relation options must be a table", 2)
  end
  local target_state = get_state(target)
  local dimensions=target_state.source and target_state.source.dimensions or {}
  local by=options.by or dimensions[1]
  local by_state=M.is_metric(by) and get_state(by) or nil
  local kind=require('typeql.native').request{operation='metrics',method='relation',dimension_count=#dimensions,by_metric=by_state~=nil,
    left={shape=target_state.shape,source=source_descriptor(target_state.source)},
    right=by_state and {shape=by_state.shape,expression_tag=by_state.expression.tag,source=source_descriptor(by_state.source)},
    input=target_state.source and source_descriptor(target_state.source.input),
    by_key=by_state and expression_key(by_state.expression),group_key=dimensions[1] and expression_key(get_state(dimensions[1]).expression)}

  return {
    _typeql_relation = relation_marker,
    kind = "metric",
    target = target,
    by = by,
  }
end


local function property_returns(parent_state, returns)
  if result_type.is_nullable(parent_state.returns) then
    return result_type.add_null(returns)
  end
  return returns
end


local function metric_relation_value(parent, descriptor, property_name)
  local parent_state = get_state(parent)
  local target = descriptor.target
  local target_state = get_state(target)
  local by = descriptor.by
  local by_state = get_state(by)
  types.analyze('relation_key',parent_state.type,by_state.type,{same_project=parent_state.project==target_state.project and parent_state.project==by_state.project,
    })

  return new_metric {
    project = parent_state.project,
    shape = "scalar",
    type = target_state.type,
    returns = property_returns(parent_state, target_state.returns),
    source = parent_state.source,
    expression = {
      tag = "metric_relation",
      name = property_name or target_state.name or "metric",
      parent = parent_state.expression,
      key = by_state.expression,
      value = target_state.expression,
      value_source = target_state.source,
    },
    formula = {
      tag = "metric_relation",
      parent = parent_state.formula or parent_state.expression,
      name = property_name or target_state.name,
      key = by_state.expression,
      value = target_state.expression,
      value_source = target_state.source,
    },
    parents = { parent, by, target },
    name = property_name or target_state.name,
    doc = target_state.doc,
  }
end





local property_value


local function semantic_property_value(parent, descriptor)
  local parent_state = get_state(parent)
  local descriptor_state = contract.state(descriptor)
  local expression = {
    tag = "property",
    parent = parent_state.expression,
    name = descriptor.name,
    source_type = parent_state.type,
  }
  return new_metric {
    project = parent_state.project,
    shape = "scalar",
    type = descriptor_state.type,
    source = parent_state.source,
    expression = expression,
    formula = {
      tag = "property",
      parent = parent_state.formula or parent_state.expression,
      name = descriptor.name,
    },
    parents = { parent },
    name = descriptor_state.name,
    doc = descriptor_state.doc,
    returns = property_returns(parent_state, descriptor_state.returns),
    unique = descriptor_state.unique == true,
    unused = descriptor_state.unused == true,
    unused_origins = descriptor_state.unused == true
        and { require('typeql.dimensions.set').name(parent_state.type) .. "." .. descriptor_state.name }
      or nil,
  }
end


property_value = function(value,name,descriptor)
  if descriptor==nil then return nil end
  if contract.is_definition(descriptor) then return semantic_property_value(value,descriptor) end
  if type(descriptor)=='function' then return descriptor(value) end
  if type(descriptor)=='table' and descriptor._typeql_relation==relation_marker then return metric_relation_value(value,descriptor,name) end
  if M.is_metric(descriptor) then return metric_relation_value(value,M.relation(descriptor),name) end
  error('unsupported property descriptor for '..name,3)
end


local function property(value,name)
  local descriptor=types.property(get_state(value).type,name)
  return property_value(value,name,descriptor)
end


local function field(metric, name)
  local state = get_state(metric)
  if state.field_map ~= nil and state.field_map[name] ~= nil then
    local value = state.field_map[name]
    return value
  end
  if state.semantic_fields ~= nil and state.semantic_fields[name] ~= nil then
    return state.semantic_fields[name]
  end
  return property(metric, name)
end
M.field=field


local namespace_put, namespace_get = util.new_state_store("TypeQL namespace")

namespace_metatable = {
  __index = function(self, key)
    local state = namespace_get(self)
    if state.kind == "fields" then
      return field(state.owner, key)
    end

    local method = operation(state.owner, key)
    if method == nil then
      return nil
    end
    return function(first, ...)
      if rawequal(first, self) then
        return method(state.owner, ...)
      end
      return method(state.owner, first, ...)
    end
  end,
  __newindex = function()
    error("TypeQL namespace is immutable", 2)
  end,
  __metatable = false,
}


local function namespace(owner, kind)
  return namespace_put(setmetatable({}, namespace_metatable), {
    owner = owner,
    kind = kind,
  })
end


metric_metatable = {
  __index = function(self, key)
    if key == "fields" then
      return namespace(self, "fields")
    elseif key == "ops" then
      return namespace(self, "ops")
    end

    local field_value = field(self, key)
    local method = operation(self, key)
    if field_value ~= nil and method ~= nil then
      error(
        "ambiguous TypeQL member "
          .. key
          .. "; use .fields."
          .. key
          .. " or .ops:"
          .. key
          .. "()",
        2
      )
    end
    return field_value or method
  end,
  __newindex = function()
    error("TypeQL metrics are immutable; use assign/rename/drop", 2)
  end,
  __tostring = function(self)
    local state = get_state(self)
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
function M.member(value,key) return metric_metatable.__index(value,key) end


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
    left={kind=require('typeql.types').state(literal_type).kind,name=require('typeql.dimensions.set').name(literal_type)},right=expected_type and {kind=require('typeql.types').state(expected_type).kind,name=require('typeql.dimensions.set').name(expected_type)}}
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


local function metric_descriptor(value)
  local state=get_state(value)
  return {shape=state.shape,kind=require('typeql.types').state(state.type).kind,type_name=require('typeql.dimensions.set').name(state.type)}
end
local function require_scalar(value,name)
  require('typeql.native').request{operation='metrics',method='scalar',name=name,left=metric_descriptor(value)}
  return get_state(value)
end
local function require_kind(value,accepted,name)
  require('typeql.native').request{operation='metrics',method='kind',name=name,left=metric_descriptor(value),accepted=accepted}
  return get_state(value)
end
local function require_compatible_types(left,right,name)
  require('typeql.native').request{operation='metrics',method='compatible',name=name,left=metric_descriptor(left),right=metric_descriptor(right)}
end


local function copy_refinements(values)
  return util.copy_array(values or {})
end


local function metric_refinement_key(value)
  local state = get_state(value)
  return expression_key(state.formula or state.expression)
end


local function type_refinement(target, subtype, preserve_null)
  return {
    target = metric_refinement_key(target),
    subtype = subtype,
    preserve_null = preserve_null ~= false,
  }
end


local function append_refinements(left, right)
  local result = copy_refinements(left)
  for _, refinement in ipairs(right or {}) do
    result[#result + 1] = refinement
  end
  return result
end


local function binary(metric,other,operator_name,result_type,accepted)
  local left=get_state(metric)
  local right_metric=ensure_metric(other,left.project,left.source,left.type)
  local right=get_state(right_metric)
  local checks={{method=accepted and 'kind' or 'scalar',name=operator_name,left=metric_descriptor(metric),accepted=accepted},
    {method='scalar',name=operator_name,left=metric_descriptor(right_metric)}}
  if accepted then checks[#checks+1]={method='right_kind',name=operator_name,right=metric_descriptor(right_metric),accepted=accepted} end
  local ast=require('typeql.ast')
  return new_metric{project=left.project,type=result_type or left.type,source=left.source,
    parents={metric,right_metric},_checks=checks,_builder={tag='binary',operator=operator_name,
      left={expression=ast.id(left.expression),formula=ast.id(left.formula or left.expression)},
      right={expression=ast.id(right.expression),formula=ast.id(right.formula or right.expression)}}}
end


local public_operation
function M.with_public_operation(spec,callback)
  local previous=public_operation;public_operation=spec
  local ok,result=xpcall(callback,debug.traceback);public_operation=previous
  if not ok then error(result,2) end
  return result
end
local function public_packet(spec,values)
  local S=require('typeql.dimensions.set');local J=require('typeql.json')
  local public
  if spec then
    public={receiver=S.state(spec.receiver).key,name=spec.name,arguments=J.array(),precision=spec.precision}
    values[#values+1]=spec.receiver
    if spec.literal_type then values[#values+1]=spec.literal_type;public.literal_type=S.state(spec.literal_type).key end
    public.literal_null=spec.literal_null
    for i,a in ipairs(spec.arguments or {}) do
      if a.type then values[#values+1]=a.type;public.arguments[i]={type=S.state(a.type).key}
      else public.arguments[i]=a end
    end
  end
  return public
end
function M.public_type(metric,spec)
  local S=require('typeql.dimensions.set')
  local values={get_state(metric).returns};local builtins={}
  for name,t in pairs(S) do if S.is(t) then values[#values+1]=t;builtins[name]=S.state(t).key end end
  local public=public_packet(spec,values)
  local semantics,preferred=S.prepare('scalar_result',get_state(metric).returns,nil,{types=values,builtins=builtins})
  local result=require('typeql.native').request{operation='metric_public',metric=get_state(metric).native_id,public=public,semantics=semantics}
  local scalar=S.decode(result,preferred)
  return S.from_key(scalar.returns,scalar)
end
local operation_types,operation_builtins
local function native_operation(metric,name,arguments,options)
  local S=require('typeql.dimensions.set');local J=require('typeql.json');local A=require('typeql.ast')
  local state=get_state(metric);options=options or {}
  if state.source.tag=='unit' then
    for i=1,arguments.n or #arguments do
      local peer=arguments[i]
      if M.is_metric(peer) and get_state(peer).source.tag~='unit' then
        metric=M.anchor(metric,peer);state=get_state(metric);break
      end
    end
  end
  if not operation_types then
    operation_types,operation_builtins={},{}
    for key,t in pairs(S) do if S.is(t) then operation_types[#operation_types+1]=t;operation_builtins[key]=S.state(t).key end end
  end
  local values={state.returns};for _,t in ipairs(operation_types) do values[#values+1]=t end
  local function argument(v)
    local st=get_state(M.is_metric(v) and v or ensure_metric(v,state.project,state.source))
    values[#values+1]=st.returns
    return {handle=st.native_id}
  end
  local args=J.array()
  for i=1,arguments.n or #arguments do args[i]=argument(arguments[i]) end
  local opts={};for k,v in pairs(options) do opts[k]=v end
  if options.returns then values[#values+1]=options.returns;opts.returns=S.state(options.returns).key end
  for _,key in ipairs{'partition','ordering'} do if options[key] then opts[key]=J.array();for i,v in ipairs(options[key]) do opts[key][i]=argument(v) end end end
  if options.mapping then
    opts.mapping=J.array()
    for i,pair in ipairs(options.mapping) do opts.mapping[i]={key=argument(pair.key),value=argument(pair.value)} end
    opts.default=argument(options.default)
  end
  local public=public_packet(public_operation,values)
  local semantics,preferred=S.prepare('scalar_result',state.returns,nil,{types=values,builtins=operation_builtins})
  local response=require('typeql.native').request{operation='metric_operation',name=name,receiver=state.native_id,arguments=args,options=opts,semantics=semantics,public=public}
  local source=state.source
  local source_id=require('typeql.native').request{operation='catalog',method='source_id',source=A.source(source)}
  if response.source_id~=source_id then
    source={tag=response.source_data.tag,key=response.source_data.key,input=state.source,dimensions={}}
    for i,id in ipairs(response.group_refs or {}) do source.dimensions[i]=native_metric(id) end
    if response.source_data.dimension_filter~=J.null and response.source_data.dimension_filter then source.dimension_filter=A.ref(response.source_data.dimension_filter) end
    A.bind_runtime(source,response.source._runtime)
  end
  local value=M.materialize(response,{project=state.project,source=source,_pins={metric}},preferred)
  local output=get_state(value)
  for _,key in ipairs{'true','false'} do
    local decoded={};for i,r in ipairs(response.refinements[key]) do decoded[i]={target=r.target,subtype=S.from_key(r.subtype),preserve_null=r.preserve_null} end
    output[key..'_refinements']=decoded
  end
  if response.public then local result=S.decode(response.public,preferred);output._operation_public=S.from_key(result.returns,result) end
  return value
end

local function compare(metric,other,operator_name)
  return native_operation(metric,'compare',util.pack(other),{operator=operator_name})
end

local function unary(metric,operator_name)
  return native_operation(metric,'unary',{}, {operator=operator_name})
end

local function call(metric,name,arguments)
  return native_operation(metric,'call',arguments or {},{call=name})
end

local function arithmetic(left, right, operator_name)
  if not M.is_metric(left) then
    local right_state = require_kind(right, { number = true }, operator_name)
    left = ensure_metric(left, right_state.project, right_state.source, types.number)
  end
  return binary(left, right, operator_name, types.number, { number = true })
end


metric_metatable.__add = function(left, right)
  return arithmetic(left, right, "+")
end
metric_metatable.__sub = function(left, right)
  return arithmetic(left, right, "-")
end
metric_metatable.__mul = function(left, right)
  return arithmetic(left, right, "*")
end
metric_metatable.__div = function(left, right)
  return arithmetic(left, right, "/")
end
metric_metatable.__unm = function(value)
  return unary(value,"-")
end
metric_metatable.__concat = function(left, right)
  if not M.is_metric(left) then
    local right_state = get_state(right)
    left = ensure_metric(left, right_state.project, right_state.source, types.string)
  end
  return binary(left, right, "||", types.string, { string = true })
end


local function plan_schema_map(plan)
  local result = {}
  for _, definition in ipairs(plan.schema) do
    result[definition.name] = definition
  end
  return result
end


local function field_metric(project, plan, definition)
  local value_type = definition.type
  if definition.physical ~= nil and definition.physical.semantic_type ~= nil then
    value_type = definition.physical.semantic_type
  end
  local returns = result_type.scalar(
    value_type,
    result_type.is_nullable(definition.returns or definition.type)
  ).returns
  return new_metric {
    project = project,
    shape = "scalar",
    type = value_type,
    returns = returns,
    source = plan,
    expression = {
      tag = "field",
      plan = plan,
      name = definition.name,
    },
    formula = definition.formula or {
      tag = "field",
      plan = plan,
      name = definition.name,
    },
    parents = definition.metric and { definition.metric } or {},
    name = definition.name,
    doc = definition.doc,
    source_definition = definition.source_definition,
    physical = definition.physical,
    unused = definition.unused == true,
    unused_origins = definition.unused_origins,
    unique = definition.unique == true,
    true_refinements = copy_refinements(definition.true_refinements),
    false_refinements = copy_refinements(definition.false_refinements),
  }
end


local plan_field_keys=setmetatable({}, {__mode='k'})
local function declared_field_keys(plan)
  if not plan then return nil end
  local schema=plan.schema or {}
  local cached=plan_field_keys[plan]
  if cached and cached.schema==schema and cached.count==#schema then return cached.fields end
  local fields=require('typeql.json').array()
  for _,definition in ipairs(schema) do
    local state=definition.metric and get_state(definition.metric)
    local formula=definition.formula or state and (state.formula or state.expression)
    fields[#fields+1]={name=definition.name,key=formula and expression_key(formula)}
  end
  plan_field_keys[plan]={schema=schema,count=#schema,fields=fields}
  return fields
end
local function rebase_expression(expression, from_plan, to_plan)
  if expression==nil then return nil end
  local graph=require('typeql.graph').snapshot(nil,{expressions={expression},shallow_plans=true,skip_grouping=true,
    referenced_plans={from_plan,to_plan}})
  local result=require('typeql.native').request{operation='expressions',method='rebase',graph=graph,
    from=is_plan(from_plan) and from_plan.id or nil,to=is_plan(to_plan) and to_plan.id or nil,
    source_fields=declared_field_keys(from_plan),target_fields=declared_field_keys(to_plan)}
  return require('typeql.ast').ref(result.values[1])
end



local function rebase_metric_to_plan(value, to_plan)
  local state = get_state(value)
  if same_source(state.source, to_plan) then
    return value
  end
  local from_plan = state.source
  if state.shape == "scalar" then
    if not is_plan(from_plan) then
      return value
    end
    return clone(value, {
      source = to_plan,
      expression = rebase_expression(state.expression, from_plan, to_plan),
    })
  end
  local ordered = {}
  local value_map = {}
  for index, child in ipairs(state.fields_ordered or {}) do
    local rebound = rebase_metric_to_plan(child, to_plan)
    ordered[index] = rebound
    value_map[get_state(rebound).name] = rebound
  end
  local semantic = {}
  for name, child in pairs(state.semantic_fields or {}) do
    semantic[name] = rebase_metric_to_plan(child, to_plan)
  end
  return clone(value, {
    source = to_plan,
    fields_ordered = ordered,
    field_map = value_map,
    semantic_fields = semantic,
  })
end


local function record_from_plan(project, plan, options)
  options = options or {}
  local values = {}
  local value_map = {}
  local docs = options.docs or {}
  for index, definition in ipairs(plan.schema) do
    local copy = {}
    for key, value in pairs(definition) do
      copy[key] = value
    end
    if docs[definition.name] ~= nil then
      copy.doc = docs[definition.name]
    end
    copy.source_definition = options.definition or copy.source_definition
    local metric = field_metric(project, plan, copy)
    values[index] = metric
    value_map[copy.name] = metric
  end

  local semantic_fields = {}
  for name, value in pairs(options.semantic_fields or {}) do
    local rebased = rebase_metric_to_plan(value, plan)
    semantic_fields[name] = clone(rebased, {
      source_definition = options.definition
        or get_state(rebased).source_definition,
    })
  end

  return new_metric {
    project = project,
    shape = "row",
    type = options.type or types.record,
    source = plan,
    expression = { tag = "record", plan = plan },
    formula = { tag = "record", plan = plan },
    fields_ordered = values,
    field_map = value_map,
    semantic_fields = semantic_fields,
    name = options.name or plan.name,
    doc = options.doc,
    definition = options.definition,
    plan = plan,
  }
end


function M.value_rows(project, name, schema, rows, identity_name, fact_domain)
  return record_from_plan(project,new_plan {tag="values",name=name,schema=schema,rows=rows,identity=identity_name or "value",fact_domain=fact_domain,
    _project_id=project and require('typeql.project').state(project).native_id}, {name=name})
end

function M.cross_rows(project, left, right)
  local function key(row)
    local st=get_state(row)
    local found=st.field_map[st.plan.identity or "__fact"] or st.field_map.value
    if found then return found end
    if st.field_map.left and st.field_map.right then
      return M.scalar_call(st.field_map.left,"tuple",types.any,{st.field_map.right})
    end
    local args={}
    for i=2,#st.fields_ordered do args[#args+1]=st.fields_ordered[i] end
    assert(st.fields_ordered[1],"product component needs at least one metric")
    return M.scalar_call(st.fields_ordered[1],"tuple",types.any,args)
  end
  if rawequal(get_state(left).plan,get_state(right).plan) then
    local entries={}
    for _,field in ipairs(get_state(right).fields_ordered) do entries[#entries+1]={get_state(field).name,field} end
    right=M.derive_model(right,fields_module.new(entries))
  end
  local l,r=key(left),key(right)
  local schema={{name="left",type=get_state(l).type,metric=l},{name="right",type=get_state(r).type,metric=r}}
  local projections={left={},right={}}
  for _,side in ipairs{'left','right'} do
    local row=side=='left' and left or right
    for i,field in ipairs(get_state(row).fields_ordered) do
      local state=get_state(field)
      local name='__'..side..'_'..i
      schema[#schema+1]={name=name,type=state.type,returns=state.returns,metric=field}
      projections[side][state.name]=name
    end
  end
  local plan=new_plan {tag="cross",name="CartesianProduct",left=get_state(left).plan,right=get_state(right).plan,
    projections=projections,schema=schema}
  return record_from_plan(project,plan,{name=plan.name})
end

-- Public frontend operations provide checked result types to the SQL IR.
function M.anchor(value, receiver)
  local state=get_state(receiver)
  return clone(ensure_metric(value,state.project,state.source),{project=state.project})
end

function M.scalar_call(value, name, returns, arguments)
  return native_operation(value,'call',arguments or {},{call=name,returns=returns})
end
function M.with_formula(value, formula)
  return clone(value, {formula=formula})
end

local function normalized_model_fields(spec)
  local raw = spec.metrics or {}
  if M.is_metric(raw) then
    local state = get_state(raw)
    if state.shape ~= "row" then
      error("model metrics must be a field map or row metric", 2)
    end
    local entries = {}
    for _, value in ipairs(state.fields_ordered or {}) do
      local value_state = get_state(value)
      entries[#entries + 1] = {
        value_state.name,
        value,
        value_state.doc,
      }
    end
    return fields_module.new(entries)
  end
  return fields_module.new(raw)
end


local row_project
local metric_named


local function named_declaration_location()
  local info = debug.getinfo(3, "Sl")
  if info == nil
    or type(info.source) ~= "string"
    or info.source:sub(1, 1) ~= "@"
    or type(info.currentline) ~= "number"
    or info.currentline < 1
  then
    return nil
  end
  return {
    path = info.source:sub(2),
    line = info.currentline,
  }
end


local function derived_model_source(project, name, fields)
  local entries=fields:entries()
  local descriptions=require('typeql.json').array()
  for i,entry in ipairs(entries) do
    local raw=M.is_metric(entry.value) and get_state(entry.value) or nil
    descriptions[i]={name=entry.name,declared=contract.is_field(entry.value),metric=raw~=nil,
      same_project=raw and (raw.project==nil or raw.project==project or
        require('typeql.project').state(raw.project).native_id==require('typeql.project').state(project).native_id),source=raw and source_descriptor(raw.source)}
  end
  local analysis=require('typeql.native').request{operation='metrics',method='model_source',name=name,fields=descriptions}
  local selected=entries[analysis.source]
  return analysis.formula,selected and get_state(selected.value).source
end


function M.model(project, spec)
  spec = spec or {}
  local name=util.assert_name(spec.name,'model name')
  local schema={}
  local declared_fields=normalized_model_fields(spec)
  local has_formula, formula_source = derived_model_source(
    project,
    name,
    declared_fields
  )
  if spec.source then
    local source_state=get_state(spec.source)
    assert(source_state.project==project, 'derive source belongs to another project')
    local explicit=source_state.plan or source_state.source
    assert(not formula_source or same_source(formula_source,explicit), 'derive source conflicts with metric sources')
    formula_source=explicit
    has_formula=true
  end
  if has_formula then
    if formula_source == nil or not is_plan(formula_source) then
      error(
        "derived model " .. name
          .. " needs a source dimension; set source = Rows or include a metric backed by a row model",
        2
      )
    end
    local input = record_from_plan(project, formula_source, {
      name = formula_source.name,
    })
    return clone(
      metric_named(row_project(input, declared_fields), name, spec.doc),
      { definition = spec.definition }
    )
  end

  for _, entry in ipairs(declared_fields:entries()) do
    local declaration = entry.value
    if not contract.is_field(declaration) then
      error(
        "source-free model field "
          .. name
          .. "."
          .. entry.name
          .. " requires an explicit return declaration",
        2
      )
    end
    local type_project = types.state(declaration.type).project
    if type_project ~= nil and not rawequal(type_project, project) then
      error("model field " .. name .. "." .. entry.name .. " uses a type from another project", 2)
    end
    schema[#schema + 1] = {
      name = entry.name,
      type = declaration.type,
      returns = declaration.returns,
      doc = declaration.doc or entry.description,
      nullable = result_type.is_nullable(declaration.returns),
      unique = declaration.unique,
      unused = declaration.unused,
      unused_origins = declaration.unused
          and { name .. "." .. entry.name }
        or nil,
    }
  end
  local plan = new_plan {
    tag = "model",
    _project_id = require('typeql.project').state(project).native_id,
    name = name,
    schema = schema,
    identity = spec.identity,
  }
  return record_from_plan(project, plan, {
    name = name,
    doc = spec.doc,
    definition = spec.definition,
  })
end

-- Declaration-time lowering for the dimension API. Independent declarations
-- get distinct field names; existing expression nodes retain the same plan.
function M.declare_field(record, name, returns, options)
  local state = get_state(record)
  assert(state.shape == "row" and state.plan.tag == "model",
    "declarations require a virtual dimension")
  assert(state.field_map[name] == nil, "duplicate lowered metric " .. name)
  options = options or {}
  local scalar = result_type.scalar(returns)
  local definition={
    name = name, type = scalar.type, returns = scalar.returns,
    nullable = scalar.nullable, unique = options.unique == true,
    doc = options.doc, formula = options.formula,unused=options.unused==true,
  }
  state.plan.schema[#state.plan.schema + 1] = definition
  require("typeql.ast").update_plan(state.plan)
  -- Existing field handles already point at this plan. Appending a column
  -- changes neither their expression nor their scalar type.
  definition.source_definition=state.definition
  local field=field_metric(state.project,state.plan,definition)
  state.fields_ordered[#state.fields_ordered+1]=field
  state.field_map[name]=field
  -- The row descriptor also owns its field directory. Republish that small
  -- descriptor while keeping the existing field expressions and Lua handle.
  new_metric(state,record)
  return state.field_map[name]
end

-- The dimension frontend checks set inclusion (or inserts a membership guard)
-- before this representation-preserving conversion.
function M.dimension_cast(value, value_type)
  local state = get_state(value)
  return clone(value, { returns = result_type.scalar(value_type,
    result_type.is_nullable(state.returns)).returns })
end


local function row_materialized_as(record, spec)
  local state = get_state(record)
  if state.shape ~= "row" then
    error("materialized_as expects a model", 2)
  end
  spec = spec or {}
  local database = util.assert_name(spec.database, "materialized database name")
  local table_name = util.assert_name(spec.table, "materialized table name")
  local name = util.assert_name(state.name, "materialized model name")
  if spec.name ~= nil or spec.columns ~= nil then
    error(
      "materialized_as accepts only database and table; column names are model field names",
      2
    )
  end
  if state.materialization ~= nil then
    error("model " .. name .. " is already materialized", 2)
  end

  local materialized = clone(record, {
    materialization_origin = record,
    materialization_definition = named_declaration_location(),
    materialization = {
      database = database,
      table = table_name,
    },
  })
  state.project:_register_materialization(name, materialized)
  return materialized
end


local function row_materialization(record)
  local value = get_state(record).materialization
  if value == nil then
    return nil
  end
  return {
    database = value.database,
    table = value.table,
  }
end


-- A physical read is a separate execution plan. Never attach it to the
-- semantic model's formula graph or register a second public source.
function M.materialization_read(record)
  local state = get_state(record)
  local storage = assert(state.materialization, "expected a materialization")
  local schema = {}
  for index, field in ipairs(state.fields_ordered) do
    local value = get_state(field)
    schema[index] = {
      name = value.name,
      type = value.type,
      returns = value.returns,
      unique = value.unique,
      unused = value.unused,
      unused_origins = value.unused_origins,
      physical = {
        table = storage.database .. "." .. storage.table,
        -- Snowflake folds ordinary storage identifiers to upper case. Keep
        -- semantic field aliases unchanged, as the conformance checker does.
        column = state.project.dialect == "snowflake" and value.name:upper() or value.name,
        type = value.type,
        nullable = result_type.is_nullable(value.returns),
        unique = value.unique,
      },
    }
  end
  return record_from_plan(state.project, new_plan {
    tag = "table",
    _project_id = state.project and require('typeql.project').state(state.project).native_id,
    name = state.name,
    table = storage.database .. "." .. storage.table,
    schema = schema,
  })
end


-- Used only after the reverse builder proves the expression is realizable
-- from the selected physical read and has the template's result type.
function M.reverse_expression(template, read, expression)
  local state = get_state(template)
  return new_metric {
    project = state.project,
    source = get_state(read).source,
    expression = expression,
    formula = expression,
    returns = state.returns,
    name = state.name,
    doc = state.doc,
    unique = state.unique,
    unused = state.unused,
    unused_origins = state.unused_origins,
  }
end


local function current_docs(record)
  local state = get_state(record)
  local result = {}
  for _, metric in ipairs(state.fields_ordered or {}) do
    local metric_state = get_state(metric)
    result[metric_state.name] = metric_state.doc
  end
  return result
end


local function definitions_from_metrics(metrics, docs)
  local result = {}
  for index, item in ipairs(metrics) do
    local state = get_state(item.metric)
    result[index] = {
      name = item.name,
      type = state.type,
      returns = state.returns,
      doc = item.doc ~= nil and item.doc or (docs and docs[item.name]),
      metric = item.metric,
      physical = state.physical,
      formula = state.formula,
      unused = state.unused == true,
      unused_origins = state.unused_origins,
      nullable = result_type.is_nullable(state.returns),
      unique = state.unique == true,
      true_refinements = copy_refinements(state.true_refinements),
      false_refinements = copy_refinements(state.false_refinements),
    }
  end
  return result
end


local function clone_row_options(record)
  local state = get_state(record)
  return {
    name = state.name,
    doc = state.doc,
    semantic_fields = util.copy_map(state.semantic_fields or {}),
    definition = state.definition,
  }
end


local function metric_is_group_dimension(value, group_source)
  local dimensions=require('typeql.json').array()
  for _,dimension in ipairs(group_source and group_source.dimensions or {}) do
    local expression=get_state(dimension).expression
    dimensions[#dimensions+1]={key=expression_key(expression),inner_key=(expression.tag=='cube' or expression.tag=='top') and expression_key(expression.value) or nil}
  end
  return require('typeql.native').request{operation='metrics',method='group_dimension',left=source_descriptor(group_source),dimensions=dimensions,
    key=expression_key(get_state(value).expression)}
end


local align_metric_to_source


align_metric_to_source = function(value, target_source)
  local state = get_state(value)
  local action=require('typeql.native').request{operation='metrics',method='align',left=source_descriptor(state.source),right=source_descriptor(target_source),
    shape=state.shape,expression_tag=state.expression and state.expression.tag,group_dimension=metric_is_group_dimension(value,target_source)}
  if action=='source' then return rawequal(state.source,target_source) and value or clone(value,{source=target_source}) end

  local ordered = {}
  local value_map = {}
  for index, child in ipairs(state.fields_ordered or {}) do
    local aligned = align_metric_to_source(child, target_source)
    ordered[index] = aligned
    value_map[get_state(aligned).name] = aligned
  end
  local semantic = {}
  for name, child in pairs(state.semantic_fields or {}) do
    semantic[name] = align_metric_to_source(child, target_source)
  end
  return clone(value, {
    source = target_source,
    fields_ordered = ordered,
    field_map = value_map,
    semantic_fields = semantic,
  })
end


function M.is_group_key(value) return metric_is_group_dimension(value,get_state(value).source) end
function M.group_key(value,source)
  local aligned=align_metric_to_source(value,source)
  local sets=require('typeql.dimensions.set')
  local result=sets.request('group_key_type',get_state(aligned).returns,nil,{expression=require('typeql.ast').id(get_state(value).expression)})
  local returns=sets.from_key(result,result)
  return returns==get_state(aligned).returns and aligned or clone(aligned,{returns=returns})
end
function M.grouping_flag(value,source)
  local state=get_state(value)
  assert(state.expression.tag=='cube','grouping flag requires a cube key')
  return new_metric{project=state.project,type=types.number,nullable=false,source=source,
    expression={tag='grouping_flag',value=state.expression.value},parents={value}}
end


local function collection_from_items(record, items, options)
  options = options or {}
  local state = get_state(record)
  local target_source = options.source or state.source
  local ordered = {}
  local value_map = {}
  for index, item in ipairs(items) do
    local value = align_metric_to_source(item.metric, target_source)
    local value_state = get_state(value)
    value = clone(value, {
      name = item.name,
      doc = item.doc ~= nil and item.doc or value_state.doc,
    })
    ordered[index] = value
    value_map[item.name] = value
  end
  return new_metric {
    project = state.project,
    shape = state.shape,
    type = state.type,
    source = target_source,
    expression = {
      tag = state.is_result and "result" or "struct",
      description = options.doc or state.doc,
    },
    fields_ordered = ordered,
    field_map = value_map,
    semantic_fields = util.copy_map(state.semantic_fields or {}),
    name = options.name or state.name,
    doc = options.doc ~= nil and options.doc or state.doc,
    is_result = state.is_result == true,
  }
end


-- Group-key aliases are immutable source metadata, not measures. They survive
-- projections and windows without entering metrics() or arithmetic on measures.
function M.name_group_keys(value,names)
  local state=get_state(value)
  local json=require('typeql.json')
  local ast=require('typeql.ast')
  local dimensions,entries,fields=json.array(),json.array(),json.object()
  for i,key in ipairs(state.source.dimensions or {}) do dimensions[i]=ast.id(get_state(key).expression) end
  for name,index in pairs(names) do entries[#entries+1]={name=name,index=index} end
  for name,field in pairs(state.field_map or {}) do fields[name]=ast.id(get_state(field).expression) end
  local source=util.copy_map(state.source)
  source.key_names=require('typeql.native').request{operation='metrics',method='group_keys',left=source_descriptor(state.source),
    dimensions=dimensions,names=entries,fields=fields,existing=json.object(util.copy_map(state.source.key_names or {}))}
  if state.shape=='scalar' then return clone(value,{source=source}) end
  local items={}
  for _,field in ipairs(state.fields_ordered) do
    local s=get_state(field);items[#items+1]={name=s.name,metric=field,doc=s.doc}
  end
  return collection_from_items(value,items,{source=source})
end


local function refinements_from_conditions(conditions)
  local result = {}
  for _, condition in ipairs(conditions) do
    local state = get_state(condition)
    result = append_refinements(result, state.true_refinements)
  end
  return result
end


local function refine_metric_tree(value,refinements)
  if #refinements==0 then return value end
  local sets=require('typeql.dimensions.set')
  local json=require('typeql.json')
  local constraints,types=json.array(),{}
  for i,r in ipairs(refinements) do
    types[i]=r.subtype
    constraints[i]={target=r.target,type=sets.state(r.subtype).key,preserve_null=r.preserve_null}
  end
  local semantics,preferred=sets.prepare('refine_metrics',nil,nil,{types=types})
  local response=require('typeql.native').request{operation='metric_refine',metric=get_state(value).native_id,
    semantics=semantics,refinements=constraints}
  local pins={value}
  for _,entry in ipairs(response.changed) do
    local original=get_state(native_metric(entry.original))
    local state=util.copy_map(original)
    state.syntax=nil;state._pins=pins
    local record=entry.metric
    if state.shape~='scalar' then
      state.fields_ordered={};state.field_map={};state.semantic_fields={}
      for i,id in ipairs(record.ordered_fields) do state.fields_ordered[i]=native_metric(id) end
      for name,id in pairs(record.fields) do state.field_map[name]=native_metric(id) end
      for name,id in pairs(record.semantic_fields or {}) do state.semantic_fields[name]=native_metric(id) end
    end
    local restored=M.materialize(record,state,preferred)
    if original.physical then state.physical=util.copy_map(original.physical);state.physical.semantic_type=state.type end
    pins[#pins+1]=restored
  end
  return native_metric(response.root)
end


local function row_filter(record, ...)
  local state = get_state(record)
  if state.shape ~= "row" or state.plan == nil then
    error("filter expects a row metric backed by a row plan", 2)
  end
  local packed = util.pack(...)
  if packed.n == 0 then
    return record
  end
  local conditions = {}
  for index = 1, packed.n do
    conditions[index] = ensure_metric(
      packed[index],
      state.project,
      state.source,
      types.boolean
    )
    require_kind(conditions[index], { boolean = true }, "filter condition")
  end
  local refinements = refinements_from_conditions(conditions)

  local refined=refine_metric_tree(record,refinements)
  local schema = {}
  for index, metric in ipairs(get_state(refined).fields_ordered) do
    local metric_state = get_state(metric)
    schema[index] = {
      name = metric_state.name,
      type = metric_state.type,
      returns = metric_state.returns,
      doc = metric_state.doc,
      metric = metric,
      physical = metric_state.physical,
      formula = metric_state.formula,
      unused = metric_state.unused == true,
      unused_origins = metric_state.unused_origins,
      nullable = metric_state._engine_nullable,
      unique = metric_state.unique == true,
      true_refinements = copy_refinements(metric_state.true_refinements),
      false_refinements = copy_refinements(metric_state.false_refinements),
    }
  end
  local plan = new_plan {
    tag = "filter",
    name = state.name,
    input = state.plan,
    conditions = conditions,
    schema = schema,
  }
  local filtered = record_from_plan(
    state.project,
    plan,
    clone_row_options(refined)
  )
  return filtered
end


local function normalize_field(record_state, entry, existing)
  if contract.is_field(entry.value) then
    local declaration = entry.value
    local tag = declaration.unused and "unused" or "field"
    local value = new_metric {
      project = record_state.project,
      shape = "scalar",
      type = declaration.type,
      returns = declaration.returns,
      source = record_state.source,
      expression = {
        tag = tag,
        plan = record_state.plan,
        name = entry.name,
      },
      formula = {
        tag = tag,
        plan = record_state.plan,
        name = entry.name,
      },
      name = entry.name,
      doc = declaration.doc or entry.description,
      unused = declaration.unused,
      unused_origins = declaration.unused
          and { (record_state.name or "<model>") .. "." .. entry.name }
        or nil,
      nullable = result_type.is_nullable(declaration.returns),
      unique = declaration.unique,
    }
    return {
      name = entry.name,
      metric = value,
      type = declaration.type,
      returns = declaration.returns,
      doc = declaration.doc or entry.description,
      unused = declaration.unused,
      nullable = result_type.is_nullable(declaration.returns),
      unique = declaration.unique,
    }
  end
  local expected_type = existing and get_state(existing).type or nil
  local metric = ensure_metric(
    entry.value,
    record_state.project,
    record_state.source,
    expected_type
  )
  local state = get_state(metric)
  return {
    name = entry.name,
    metric = metric,
    type = state.type,
    doc = entry.description or (existing and get_state(existing).doc),
    physical = state.physical,
  }
end


row_project = function(record, field_set, options)
  local state = get_state(record)
  if state.shape ~= "row" then
    error("project expects a row metric", 2)
  end
  field_set = fields_module.new(field_set)
  options = options or {}

  local items = {}
  local indexes = {}
  local except = {}
  for _, name in ipairs(options.except or {}) do
    except[name] = true
  end

  if options.keep == "*" then
    for _, metric in ipairs(state.fields_ordered) do
      local metric_state = get_state(metric)
      if not except[metric_state.name] then
        indexes[metric_state.name] = #items + 1
        items[#items + 1] = {
          name = metric_state.name,
          metric = metric,
          type = metric_state.type,
          doc = metric_state.doc,
          physical = metric_state.physical,
        }
      end
    end
  end

  for _, entry in ipairs(field_set:entries()) do
    local existing = state.field_map[entry.name]
    local item = normalize_field(state, entry, existing)
    local index = indexes[entry.name]
    if index ~= nil then
      items[index] = item
    else
      indexes[entry.name] = #items + 1
      items[#items + 1] = item
    end
  end

  if state.plan == nil then
    return collection_from_items(record, items)
  end

  local plan = new_plan {
    tag = "project",
    name = state.name,
    input = state.plan,
    schema = definitions_from_metrics(items),
  }
  return record_from_plan(state.project, plan, clone_row_options(record))
end


local function row_assign(record, ...)
  local entries = {}
  for index = 1, select("#", ...) do
    local field_set = fields_module.new(select(index, ...))
    for _, entry in ipairs(field_set:entries()) do
      entries[#entries + 1] = {
        entry.name,
        entry.value,
        entry.description,
      }
    end
  end
  return row_project(record, fields_module.new(entries), { keep = "*" })
end


local function row_unique_identity(record, operation_name)
  local state=get_state(record)
  local fields=require('typeql.json').array()
  for _,value in ipairs(state.fields_ordered or {}) do
    local field=get_state(value)
    fields[#fields+1]={unique=field.unique==true,physical_unique=field.physical and field.physical.unique,
      key=expression_key(field.formula or field.expression)}
  end
  local index=require('typeql.native').request{operation='metrics',method='unique_identity',name=operation_name,shape=state.shape,fields=fields}
  return state.fields_ordered[index]
end


local function row_fields_operation(record,name,arguments)
  local J=require('typeql.json')
  local packet={operation='row_fields',receiver=get_state(record).native_id,name=name}
  if name=='rename' then packet.mapping=J.object(arguments) else packet.names=J.array(arguments or {}) end
  local response=require('typeql.native').request(packet)
  local entries={}
  for i,field in ipairs(response) do entries[i]={field.name,native_metric(field.handle),field.doc~=J.null and field.doc or nil} end
  return row_project(record,fields_module.new(entries))
end
local function row_rename(record,mapping) return row_fields_operation(record,'rename',mapping) end
local function row_drop(record,names) return row_fields_operation(record,'drop',names) end
local function row_select(record,names) return row_fields_operation(record,'select',names) end

local function row_describe(record, descriptions)
  local state = get_state(record)
  local docs = current_docs(record)
  for name, description in pairs(descriptions or {}) do
    if state.field_map[name] == nil then
      error("cannot describe absent field " .. name, 2)
    end
    docs[name] = description
  end
  local options = clone_row_options(record)
  options.docs = docs
  if state.plan == nil then
    local items = {}
    for _, value in ipairs(state.fields_ordered or {}) do
      local value_state = get_state(value)
      items[#items + 1] = {
        name = value_state.name,
        metric = value,
        doc = docs[value_state.name],
      }
    end
    return collection_from_items(record, items)
  end
  return record_from_plan(state.project, state.plan, options)
end


metric_named = function(metric, name, doc, definition)
  util.assert_name(name, "metric name")
  local state = get_state(metric)
  if state.shape == "row" and state.plan ~= nil then
    local options = clone_row_options(metric)
    options.name = name
    options.doc = doc
    options.definition = definition or options.definition
    return record_from_plan(state.project, state.plan, options)
  end
  return clone(metric, {
    name = name,
    doc = doc,
    definition = definition or state.definition,
  })
end


local function metric_named_at_callsite(metric, name, doc)
  return metric_named(metric, name, doc, named_declaration_location())
end


local function row_alias(record, field_set)
  local state = get_state(record)
  local semantic = util.copy_map(state.semantic_fields or {})
  for _, entry in ipairs(fields_module.new(field_set):entries()) do
    semantic[entry.name] = ensure_metric(
      entry.value,
      state.project,
      state.source
    )
    if entry.description ~= nil then
      semantic[entry.name] = clone(semantic[entry.name], { doc = entry.description })
    end
  end
  local options = clone_row_options(record)
  options.semantic_fields = semantic
  if state.plan == nil then
    return clone(record, { semantic_fields = semantic })
  end
  return record_from_plan(state.project, state.plan, options)
end


local function row_nest(record, name, doc, field_set)
  local state = get_state(record)
  local ordered = {}
  local map = {}
  for _, entry in ipairs(fields_module.new(field_set):entries()) do
    local metric = ensure_metric(entry.value, state.project, state.source)
    local metric_state = get_state(metric)
    metric = clone(metric, {
      name = entry.name,
      doc = entry.description or metric_state.doc,
    })
    ordered[#ordered + 1] = metric
    map[entry.name] = metric
  end
  local nested = new_metric {
    project = state.project,
    shape = "struct",
    type = types.record,
    source = state.source,
    expression = { tag = "struct", name = name },
    fields_ordered = ordered,
    field_map = map,
    name = name,
    doc = doc,
    parents = { record },
  }
  local semantic = util.copy_map(state.semantic_fields or {})
  semantic[name] = nested
  local options = clone_row_options(record)
  options.semantic_fields = semantic
  if state.plan == nil then
    return clone(record, { semantic_fields = semantic })
  end
  return record_from_plan(state.project, state.plan, options)
end


local function result_unused_origins(value)
  return require('typeql.native').request{operation='dependencies',method='origins',id=get_state(value).native_id}
end


function M.result(description, field_set)
  field_set = fields_module.new(field_set)
  local entries = field_set:entries()
  local descriptions,projects,known=require('typeql.json').array(),{},{}
  for i,entry in ipairs(entries) do
    local raw=M.is_metric(entry.value) and get_state(entry.value) or nil
    local project=raw and raw.project
    if project and not known[project] then projects[#projects+1]=project;known[project]=#projects end
    descriptions[i]={metric=raw~=nil and raw.source.tag~='unit',project=known[project],source=raw and source_descriptor(raw.source)}
  end
  local analysis=require('typeql.native').request{operation='metrics',method='result_source',fields=descriptions}
  local project=projects[analysis.project]
  local selected=entries[analysis.source]
  local preferred_source=selected and get_state(selected.value).source or unit_source

  local ordered = {}
  local map = {}
  for _, entry in ipairs(entries) do
    local metric
    if M.is_metric(entry.value) then
      metric = entry.value
    else
      metric = ensure_metric(entry.value, project, preferred_source)
    end
    metric = align_metric_to_source(metric, preferred_source)
    local state = get_state(metric)
    metric = clone(metric, {
      name = entry.name,
      doc = entry.description or state.doc,
    })
    ordered[#ordered + 1] = metric
    map[entry.name] = metric
  end

  local result = new_metric {
    project = project,
    shape = "row",
    type = types.record,
    source = preferred_source,
    expression = { tag = "result", description = description },
    fields_ordered = ordered,
    field_map = map,
    semantic_fields = {},
    name = "Result",
    doc = description,
    is_result = true,
  }
  for _, value in ipairs(ordered) do
    local origins = result_unused_origins(value)
    if #origins > 0 then
      error("result field " .. get_state(value).name
        .. " depends on unused metric " .. table.concat(origins, ", "), 2)
    end
  end
  return result
end


local function flatten_dimensions(value)
  if value == nil then
    return {}
  end
  if M.is_metric(value) then
    local state = get_state(value)
    if state.shape == "pair" then
      return util.copy_array(state.components)
    end
    return { value }
  end
  if type(value) == "table" then
    local result = {}
    for _, dimension in ipairs(value) do
      for _, item in ipairs(flatten_dimensions(dimension)) do
        result[#result + 1] = item
      end
    end
    for key in pairs(value) do
      if type(key) ~= "number" or key < 1 or key > #value or key % 1 ~= 0 then
        error("aggregation dimensions must be an array", 3)
      end
    end
    return result
  end
  error("aggregation dimension must be a metric, pair, or array", 3)
end


local function aggregate(metric,function_name,by)
  return native_operation(metric,'aggregate',flatten_dimensions(by),{aggregate=function_name})
end

function M.with_dimension_filter(value, condition)
  local state = get_state(value)
  assert(state.expression.tag == "aggregate", "dimension filter requires an aggregate")
  local predicate = get_state(condition).expression
  local expression = util.copy_map(state.expression)
  expression.dimension_filter = predicate
  local source = util.copy_map(state.source)
  source.key = require('typeql.native').request{operation='operations',method='filtered_source_key',base=source.key,predicate=require('typeql.ast').id(predicate)}
  source.dimension_filter = predicate
  local formula = util.copy_map(state.formula or state.expression)
  formula.dimension_filter = get_state(condition).formula or predicate
  return clone(value, { source = source, expression = expression, formula = formula })
end


function M.pair(...)
  local packed = util.pack(...)
  if packed.n < 2 then
    error("tq.pair expects at least two dimensions", 2)
  end
  local components = {}
  local project = nil
  local source = nil
  for index = 1, packed.n do
    local value = packed[index]
    if not M.is_metric(value) then
      error("pair component #" .. index .. " is not a metric", 2)
    end
    local state = require_scalar(value, "pair")
    project = project or state.project
    source = source or state.source
    if not same_source(source, state.source) then
      error("pair components must have the same source", 2)
    end
    components[#components + 1] = value
  end
  local expressions = {}
  for index, value in ipairs(components) do
    expressions[index] = get_state(value).expression
  end
  return new_metric {
    project = project,
    shape = "pair",
    type = types.pair,
    source = source,
    expression = { tag = "pair", values = expressions },
    components = components,
    parents = util.copy_array(components),
  }
end


local function merge_result(left,right,mode,project,name)
  if left==nil then return right end
  local S=require('typeql.dimensions.set')
  local result=S.request('merge_metric',left,right,{mode=mode})
  return S.from_key(result.type,result)
end

function M.one_of(values, options)
  options = options or {}
  if type(values) ~= "table" or #values < 2 then
    error("tq.one_of expects an array of at least two metrics", 2)
  end
  for index, value in ipairs(values) do
    if not M.is_metric(value) then
      error("one_of alternative #" .. index .. " is not a metric", 2)
    end
  end

  local first_state = get_state(values[1])
  if first_state.shape == "row" then
    local sets=require('typeql.dimensions.set')
    local json=require('typeql.json')
    local ids=json.array()
    for i,branch in ipairs(values) do ids[i]=get_state(branch).native_id end
    local semantics,preferred=sets.prepare('row_union_schema')
    local response=sets.decode(require('typeql.native').request{operation='row_union_schema',metrics=ids,semantics=semantics},preferred)
    local definitions={}
    for i,field in ipairs(response.fields) do definitions[i]={name=field.name,type=sets.from_key(field.type,response),
      doc=field.doc~=json.null and field.doc or nil,nullable=field.nullable,unique=field.unique} end
    local branches = {}
    for index, id in ipairs(response.inputs) do
      branches[index] = get_state(native_metric(id)).plan
    end
    local plan = new_plan {
      tag = "union",
      name = options.name or "Union",
      branches = branches,
      schema = definitions,
      definition = options.definition,
    }
    return record_from_plan(first_state.project, plan, {
      name = options.name or "Union",
      doc = options.doc,
      definition = options.definition,
    })
  end

  local value_type = nil
  for _, value in ipairs(values) do
    local candidate_type = get_state(value).type
    value_type=merge_result(value_type,candidate_type,'union',first_state.project)
  end
  value_type = value_type or types.null

  local branches = {}
  local alternatives = {}
  for index, value in ipairs(values) do
    local state = require_scalar(value, "one_of")
    if state.project ~= first_state.project then
      error("one_of alternatives must belong to one project", 2)
    end
    if state.source.tag == "group" then
      error("scalar one_of over aggregated metrics is not supported", 2)
    end
    local input = plan_from_source(state.source)
    if input == nil then
      error("scalar one_of alternatives need row-backed sources", 2)
    end
    branches[index] = new_plan {
      tag = "project",
      name = options.name or "UnionValueBranch",
      input = input,
      schema = {
        {
          name = "value",
          type = value_type,
          doc = options.doc,
          metric = value,
        },
      },
    }
    alternatives[index] = state.formula or state.expression
  end
  local plan = new_plan {
    tag = "union",
    name = options.name or "ValueUnion",
    branches = branches,
    schema = {
      { name = "value", type = value_type, doc = options.doc },
    },
  }
  local row = record_from_plan(first_state.project, plan, {
    name = options.name or "ValueUnion",
    doc = options.doc,
  })
  return clone(row.value, {
    name = options.name,
    doc = options.doc,
    formula = { tag = "value_union", alternatives = alternatives },
    parents = util.copy_array(values),
  })
end


local function metric_as_type(metric, value_type)
  local state = get_state(metric)
  if state.shape ~= "scalar" then
    error("as_type expects a scalar metric", 2)
  end
  value_type = model_reference.resolve(value_type, types)
  if value_type == nil then
    error("as_type expects a TypeQL type", 2)
  end
  types.analyze('cast',state.type,value_type)
  local physical = state.physical and util.copy_map(state.physical) or nil
  if physical ~= nil then
    physical.semantic_type = value_type
  end
  return clone(metric, { type = value_type, physical = physical })
end


function M.register_base_model(model, value_type)
  require('typeql.ast').register_plan(get_state(model).plan,value_type)
  return model_reference.register(model, value_type)
end


-- Internal structural projection used by transformations and base sums.
-- Public declaration construction goes through project:derive so the source is
-- inferred from the supplied metric formulas.
function M.derive_model(record, field_set)
  return row_project(record, field_set)
end

-- A declaration creates new facts; ordinary select/assign/filter views keep
-- their input facts. The compiler constructs the synthetic key in Rust.
function M.fact_dimension(record, domain)
  local state=get_state(record)
  local columns={}
  for _,field in ipairs(state.fields_ordered) do columns[#columns+1]={get_state(field).name,field} end
  local row=row_project(record,fields_module.new(columns))
  local plan=get_state(row).plan
  plan.fact_domain=domain
  require('typeql.ast').update_plan(plan)
  return row
end

-- A grouped result is a relation too. Give it a reusable plan when an explicit
-- reverse binding needs to recover entities from repeated storage rows.
function M.result_model(result)
  local state=get_state(result)
  assert(state.shape=='row','result_model expects a row result')
  if state.plan then return result end
  local input=state.source
  while input and input.tag=='group' do input=input.input end
  assert(is_plan(input),'row result needs a source plan')
  local schema={}
  for _,field in ipairs(state.fields_ordered) do
    local f=get_state(field)
    schema[#schema+1]={name=f.name,type=f.type,returns=f.returns,metric=field,doc=f.doc}
  end
  local plan=new_plan{tag='result',name=state.name,schema=schema,input=input,result_source=state.source,
    _project_id=state.project and require('typeql.project').state(state.project).native_id}
  return record_from_plan(state.project,plan,{name=state.name,doc=state.doc})
end


local function metric_literal(metric, value, value_type)
  local state = require_scalar(metric, "literal")
  return ensure_metric(
    value,
    state.project,
    state.source,
    value_type or require('typeql.dimensions.set').literal(value, types.for_literal(value))
  )
end


local function metric_operations(metric)
  local builtin=M.builtin_interface(metric)
  local names={}
  for _,items in ipairs{builtin.functions,builtin.common_functions} do for _,item in ipairs(items) do names[#names+1]=item.name end end
  table.sort(names)
  return names
end


local function metric_metrics(metric)
  local state = get_state(metric)
  local entries = {}
  for _, value in ipairs(state.fields_ordered or {}) do
    local value_state = get_state(value)
    if not value_state.unused then
      entries[#entries + 1] = {
        value_state.name,
        value,
        value_state.doc,
      }
    end
  end
  return fields_module.new(entries)
end


local function metric_storage_fields(metric)
  local state = get_state(metric)
  local entries = {}
  for _, value in ipairs(state.fields_ordered or {}) do
    local value_state = get_state(value)
    entries[#entries + 1] = {
      value_state.name,
      value,
      value_state.doc,
    }
  end
  return fields_module.new(entries)
end


local function metric_members(metric)
  local state=get_state(metric)
  local entries,seen={},{}
  local J=require('typeql.json')
  local members=require('typeql.native').request{operation='row_members',receiver=state.native_id}
  for _,entry in ipairs(members) do
    entries[#entries+1]={entry.name,native_metric(entry.metric),entry.description~=J.null and entry.description or nil}
    seen[entry.name]=true
  end
  if state.shape == "scalar" then
    for _, name in ipairs(types.property_names(state.type)) do
      if not seen[name] then
        local value = property(metric, name)
        if M.is_metric(value) then
          entries[#entries + 1] = { name, value, get_state(value).doc }
          seen[name] = true
        end
      end
    end
  end
  return fields_module.new(entries)
end


local function immutable_array(values, label)
  return util.freeze(values, label)
end


local function interface_function_call(metric, implementation)
  return function(...)
    return implementation(metric, ...)
  end
end


function M.builtin_interface(metric,options)
  local state=get_state(metric)
  local packet={operation='operations',method='interface',shape=state.shape,kind=types.state(state.type).kind,
    groups=types.capabilities(state.type)}
  for key,value in pairs(options or {}) do packet[key]=value end
  local response=require('typeql.native').request(packet)
  for _,items in ipairs{response.functions,response.common_functions} do
    for i,item in ipairs(items) do
      local implementation=item.binding and assert(bindings[item.binding].methods[item.name],'missing builtin API binding '..item.name)
      item.binding=nil
      if implementation then item.call=interface_function_call(metric,implementation)
      elseif item.kind=='operator' then
        local name=item.name
        item.call=name=='unary -' and function() return M.negate(metric) end or function(other) return M.binary(name,metric,other) end
      end
      item.capabilities=immutable_array(item.capabilities,'TypeQL interface operation capabilities')
      items[i]=util.freeze(item,'TypeQL interface function')
    end
  end
  return response
end


local function metric_interface(metric)
  local metric_entries = {}
  for _, entry in ipairs(metric_members(metric):entries()) do
    metric_entries[#metric_entries + 1] = util.freeze({
      name = entry.name,
      metric = entry.value,
      description = entry.description,
    }, "TypeQL interface metric")
  end

  local builtin=M.builtin_interface(metric)
  local specific_functions,common_functions=builtin.functions,builtin.common_functions

  return util.freeze({
    metrics = immutable_array(metric_entries, "TypeQL interface metrics"),
    functions = immutable_array(
      specific_functions,
      "TypeQL interface specific functions"
    ),
    common_functions = immutable_array(
      common_functions,
      "TypeQL interface common functions"
    ),
  }, "TypeQL metric interface")
end


local function metric_descriptions(metric)
  local result = {}
  local state = get_state(metric)
  for _, value in ipairs(state.fields_ordered or {}) do
    local value_state = get_state(value)
    result[value_state.name] = value_state.doc
  end
  for name, value in pairs(state.semantic_fields or {}) do
    result[name] = get_state(value).doc
  end
  if state.shape == "scalar" then
    for _, name in ipairs(types.property_names(state.type)) do
      local descriptor = types.property(state.type,name)
      if contract.is_definition(descriptor) then
        result[name] = descriptor.doc
      end
    end
  end
  return result
end


local function coalesce(metric,...)
  return native_operation(metric,'coalesce',util.pack(...))
end
local function where(metric,condition,other)
  return native_operation(metric,'where',util.pack(condition,other))
end
local function choose(metric,then_value,otherwise)
  return native_operation(metric,'choose',util.pack(then_value,otherwise))
end
local function map_values(metric,mapping,options)
  local entries={}
  for _,key in ipairs(util.sorted_keys(mapping)) do entries[#entries+1]={key=key,value=mapping[key]} end
  return native_operation(metric,'map',{}, {mapping=entries,default=options and options.default})
end

function M.case(branches,default)
  assert(type(branches)=='table' and #branches>0,'tq.case expects an ordered non-empty array of branches')
  local arguments={n=2*#branches+1}
  for i,branch in ipairs(branches) do
    assert(type(branch)=='table','tq.case branches must be tables')
    local condition=rawget(branch,'when') or rawget(branch,1)
    assert(condition~=nil,'tq.case branch #'..i..' needs a condition')
    local value=rawget(branch,'then_value');if value==nil then value=rawget(branch,'then_') end;if value==nil then value=rawget(branch,2) end
    arguments[2*i-1]=condition;arguments[2*i]=value
  end
  assert(M.is_metric(arguments[1]),'tq.case branch #1 needs a metric condition')
  arguments[arguments.n]=default
  return native_operation(arguments[1],'case',arguments)
end

local function isin(metric, candidates)
  local state = require_scalar(metric, "isin")
  local values = {}
  local candidate_subtype = nil
  if M.is_metric(candidates) then
    local candidate_state = get_state(candidates)
    if candidate_state.shape == "row" then
      candidates = row_unique_identity(candidates, "isin row set")
      candidate_state = get_state(candidates)
    end
    require_scalar(candidates, "isin candidate")
    candidate_subtype = types.intersection(state.type, candidate_state.type)
    local left,right=metric_descriptor(metric),metric_descriptor(candidates)
    left.source=source_descriptor(state.source)
    right.source=source_descriptor(candidate_state.source);right.expression_tag=candidate_state.expression.tag
    local action=require('typeql.native').request{operation='metrics',method='isin',left=left,right=right}
    if action=='query' then
      return new_metric {
        project = state.project,
        type = types.boolean,
        source = state.source,
        expression = {
          tag = "in_query",
          value = state.expression,
          candidate = candidate_state.expression,
          candidate_source = candidate_state.source,
        },
        parents = { metric, candidates },
        true_refinements = candidate_subtype and {
          type_refinement(metric, candidate_subtype, false),
        } or {},
      }
    end
    values[1] = candidates
  elseif type(candidates) == "table" and candidates._typeql_keys ~= nil then
    values = util.copy_array(candidates._typeql_keys)
  elseif type(candidates) == "table" then
    values = util.copy_array(candidates)
  else
    error("isin expects an array, tq.keys(mapping), or parameter metric", 2)
  end
  local expressions = {}
  local parents = { metric }
  for index, value in ipairs(values) do
    local candidate = ensure_metric(value, state.project, state.source, state.type)
    expressions[index] = get_state(candidate).expression
    parents[#parents + 1] = candidate
  end
  return new_metric {
    project = state.project,
    type = types.boolean,
    source = state.source,
    expression = {
      tag = "in",
      value = state.expression,
      candidates = expressions,
      value_kind = require('typeql.types').state(state.type).kind,
    },
    parents = parents,
    true_refinements = candidate_subtype and {
      type_refinement(metric, candidate_subtype, false),
    } or {},
  }
end


local function null_check(metric,negated)
  return native_operation(metric,'null_check',{}, {negated=negated})
end

local function semantic_subtype(metric, target, subtype, options)
  local state = require_kind(
    metric,
    { boolean = true },
    "semantic_subtype"
  )
  target = ensure_metric(target, state.project, state.source)
  local target_state = require_scalar(target, "semantic_subtype target")
  subtype = model_reference.resolve(subtype, types) or subtype
  if not types.is_type(subtype) then
    error("semantic_subtype expects a TypeQL type or base model", 2)
  end
  local intersection = types.intersection(target_state.type, subtype)
  if intersection == nil then
    error(
      "type "
        .. require('typeql.dimensions.set').name(subtype)
        .. " is not a semantic subtype of "
        .. require('typeql.dimensions.set').name(target_state.type),
      2
    )
  end
  options = options or {}
  if type(options) ~= "table" then
    error("semantic_subtype options must be a table", 2)
  end
  return clone(metric, {
    true_refinements = append_refinements(state.true_refinements, {
      type_refinement(target, intersection, options.preserve_null ~= false),
    }),
  })
end


local function boolean_binary(metric,other,operator_name)
  return native_operation(metric,'boolean',util.pack(other),{operator=operator_name})
end

local function parameter(metric, name, description)
  local state = require_scalar(metric, "parameter")
  util.assert_name(name, "parameter name")
  if not name:match("^[A-Za-z_][A-Za-z0-9_]*$") then
    error("parameter name must be a SQL identifier", 2)
  end
  if type(description) ~= "string" or description == "" then
    error("parameter description must be a non-empty string", 2)
  end
  return new_metric {
    project = state.project,
    type = state.type,
    source = state.source,
    expression = {
      tag = "parameter",
      name = name,
      description = description,
      value_type = require('typeql.dimensions.set').name(state.type),
    },
    name = name,
    doc = description,
  }
end


local function diff(metric, start, options)
  local unit = "day"
  if type(options) == "string" then
    unit = options
  elseif type(options) == "table" and options.unit ~= nil then
    unit = options.unit
  elseif options ~= nil then
    error("diff options must be a unit string or table", 2)
  end
  local valid_units = {
    second = true,
    minute = true,
    hour = true,
    day = true,
    week = true,
    month = true,
    quarter = true,
    year = true,
  }
  if not valid_units[unit] then
    error("unsupported date difference unit " .. tostring(unit), 2)
  end
  local state = get_state(metric)
  local start_metric = ensure_metric(start, state.project, state.source)
  require_kind(
    start_metric,
    { datetime = true, date = true, time = true, month = true, year = true },
    "diff start"
  )
  return call(metric, "datediff_" .. unit, { start_metric })
end


local function temporal_contains(metric, value)
  local state = require_scalar(metric, "contains")
  if state.expression.tag ~= "parameter" then
    error("temporal :contains() expects a parameter metric", 2)
  end
  local candidate = ensure_metric(value, state.project, state.source)
  require_kind(
    candidate,
    { datetime = true, date = true, time = true, month = true, year = true },
    "temporal contains"
  )
  return new_metric {
    project = state.project,
    type = types.boolean,
    source = state.source,
    expression = {
      tag = "range_contains",
      parameter = state.expression,
      value = get_state(candidate).expression,
    },
    parents = { metric, candidate },
  }
end


local function ordered_window(metric,options,name)
  options=options or {}
  return native_operation(metric,'window',{}, {window=name,partition=flatten_dimensions(options.partition_by),ordering=flatten_dimensions(options.order_by),offset=require('typeql.native').scalar(options.offset)})
end

local function lag(metric, options) return ordered_window(metric, options, "lag") end
local function row_number(metric, options) return ordered_window(metric, options, "row_number") end

local function cube(metric) return native_operation(metric,'cube',{}) end
local function top(metric,options)
  options=options or {}
  return native_operation(metric,'top',util.pack(options.by,options.other),{limit=options.limit or 10})
end



-- A unique non-null key has at most one fact in its image. Grouping gives the
-- existing relation compiler a keyed lookup and preserves missing keys as NULL.
function M.at(value,parent)
  return metric_relation_value(parent,M.relation(value),'at')
end

-- Look up an aggregated mapping at its last defined key <= the receiver.
-- Optionally extend the first defined value backwards as well.
function M.asof(value, parent, options)
  options = options or {}
  assert(options.fallback == nil or options.fallback == "next", "asof fallback must be 'next'")
  local found = M.at(value, parent)
  local state = get_state(found)
  local expression = util.copy_map(state.expression)
  expression.asof = options.fallback or "none"
  return clone(found, { returns = result_type.add_null(state.returns),
    expression = expression, formula = expression })
end

function M.lookup_unique(parent, key, value)
  local target = value:min { by = key }
  local found = metric_relation_value(parent, M.relation(target), "inverse")
  local state = get_state(found)
  local copy = {}
  for k, v in pairs(state) do copy[k] = v end
  copy.returns = result_type.add_null(state.returns)
  copy.expression = util.copy_map(state.expression)
  copy.expression.inverse = true
  return new_metric(copy)
end


bindings = (function()
  local result = {}
  for _,item in ipairs {
    {
      name = "typeql.symbol",
      methods = {
        operations = metric_operations,
        metrics = metric_metrics,
        storage_fields = metric_storage_fields,
        members = metric_members,
        interface = metric_interface,
        descriptions = metric_descriptions,
        ir = function(metric)
          return require("typeql.ir").metric(metric)
        end,
        doc = function(metric, description)
          return clone(metric, { doc = description })
        end,
        named = metric_named_at_callsite,
        parameter = parameter,
        as_type = metric_as_type,
        literal = metric_literal,
      },
    },
    {
      name = "typeql.comparable",
      methods = {
        eq = function(metric, other)
          return compare(metric, other, "=")
        end,
        ne = function(metric, other)
          return compare(metric, other, "<>")
        end,
        isin = isin,
        is_null = function(metric)
          return null_check(metric, false)
        end,
        is_not_null = function(metric)
          return null_check(metric, true)
        end,
      },
    },
    {
      name = "typeql.ordered",
      methods = {
        lt = function(metric, other)
          return compare(metric, other, "<")
        end,
        lte = function(metric, other)
          return compare(metric, other, "<=")
        end,
        gt = function(metric, other)
          return compare(metric, other, ">")
        end,
        gte = function(metric, other)
          return compare(metric, other, ">=")
        end,
        min = function(metric, options)
          return aggregate(metric, "min", options and options.by)
        end,
        max = function(metric, options)
          return aggregate(metric, "max", options and options.by)
        end,
      },
    },
    {
      name = "typeql.nullable",
      methods = {
        coalesce = coalesce,
        where = where,
        map = map_values,
      },
    },
    {
      name = "typeql.boolean",
      methods = {
        semantic_subtype = semantic_subtype,
        and_ = function(metric, other)
          return boolean_binary(metric, other, "AND")
        end,
        or_ = function(metric, other)
          return boolean_binary(metric, other, "OR")
        end,
        not_ = function(metric)
          return unary(metric,"NOT")
        end,
        choose = choose,
        to_string = function(metric)
          return call(metric, "cast_string")
        end,
        to_number = function(metric)
          return call(metric, "cast_number")
        end,
      },
    },
    {
      name = "typeql.number",
      methods = {
        to_string = function(metric, format)
          if format ~= nil then
            return call(metric, "to_varchar", { format })
          end
          return call(metric, "cast_string")
        end,
        to_datetime = function(metric, options)
          local unit = type(options) == "table" and options.unit or options
          if unit == nil then
            error("to_datetime requires unit = 'second' or 'millisecond'", 2)
          end
          local seconds
          if unit == "second" then
            seconds = metric
          elseif unit == "millisecond" then
            seconds = metric / 1000
          else
            error("to_datetime unit must be 'second' or 'millisecond'", 2)
          end
          return call(seconds, "to_timestamp_tz")
        end,
        round = function(metric, precision)
          return call(metric, "round", { precision or 0 })
        end,
        floor = function(metric)
          return call(metric, "floor")
        end,
        ceil = function(metric)
          return call(metric, "ceil")
        end,
        abs = function(metric)
          return call(metric, "abs")
        end,
      },
    },
    {
      name = "typeql.string",
      methods = {
        lower = function(metric)
          return call(metric, "lower")
        end,
        upper = function(metric)
          return call(metric, "upper")
        end,
        strip = function(metric)
          return call(metric, "trim")
        end,
        substring = function(metric, start, length)
          local args = { start }
          if length ~= nil then
            args[2] = length
          end
          return call(metric, "substring", args)
        end,
        regexp_like = function(metric, pattern)
          return call(metric, "regexp_like", { pattern })
        end,
        contains = function(metric, candidate)
          return call(metric, "contains", { candidate })
        end,
        split_part = function(metric, delimiter, part)
          return call(metric, "split_part", { delimiter, part })
        end,
        to_number = function(metric, format)
          local arguments = format ~= nil and { format } or nil
          return call(metric, "to_number", arguments)
        end,
        to_boolean = function(metric)
          return call(metric, "cast_boolean")
        end,
        to_date = function(metric, options)
          local args = options and options.format and { options.format } or {}
          return call(metric, "to_date", args)
        end,
        to_datetime = function(metric, options)
          local args = options and options.format and { options.format } or {}
          return call(metric, "to_timestamp", args)
        end,
        to_time = function(metric, options)
          local args = options and options.format and { options.format } or {}
          return call(metric, "to_time", args)
        end,
      },
    },
    {
      name = "typeql.datetime",
      methods = {
        to_string = function(metric, format)
          if format ~= nil then
            return call(metric, "to_varchar", { format })
          end
          return call(metric, "cast_string")
        end,
        to_timezone = function(metric, timezone)
          if type(timezone) ~= "string" or timezone == "" then
            error("to_timezone expects a non-empty timezone name", 2)
          end
          return call(metric, "convert_timezone", { timezone })
        end,
        to_second = function(metric)
          return call(metric, "period_second")
        end,
        to_minute = function(metric)
          return call(metric, "period_minute")
        end,
        to_hour = function(metric)
          return call(metric, "period_hour")
        end,
        to_day = function(metric)
          return call(metric, "period_day")
        end,
        to_week = function(metric)
          return call(metric, "period_week")
        end,
        to_date = function(metric)
          return call(metric, "cast_date")
        end,
        to_time = function(metric)
          return call(metric, "cast_time")
        end,
        to_month = function(metric)
          return call(metric, "period_month")
        end,
        to_quarter = function(metric)
          return call(metric, "period_quarter")
        end,
        to_year = function(metric)
          return call(metric, "period_year")
        end,
        diff = diff,
        contains = temporal_contains,
        lag = lag,
      },
    },
    {
      name = "typeql.date",
      methods = {
        to_string = function(metric, format)
          if format ~= nil then
            return call(metric, "to_varchar", { format })
          end
          return call(metric, "cast_string")
        end,
        to_day = function(metric)
          return call(metric, "period_day")
        end,
        to_week = function(metric)
          return call(metric, "period_week")
        end,
        to_month = function(metric)
          return call(metric, "period_month")
        end,
        to_quarter = function(metric)
          return call(metric, "period_quarter")
        end,
        to_year = function(metric)
          return call(metric, "period_year")
        end,
        to_datetime = function(metric)
          return call(metric, "cast_timestamp")
        end,
        diff = diff,
        contains = temporal_contains,
        lag = lag,
      },
    },
    {
      name = "typeql.time",
      methods = {
        to_string = function(metric, format)
          if format ~= nil then
            return call(metric, "to_varchar", { format })
          end
          return call(metric, "cast_string")
        end,
        to_hour = function(metric)
          return call(metric, "hour")
        end,
      },
    },
    {
      name = "typeql.year",
      methods = {
        to_number = function(metric)
          return call(metric, "year")
        end,
      },
    },
    {
      name = "typeql.aggregate_any",
      methods = {
        count = function(metric, options)
          return aggregate(metric, "count", options and options.by)
        end,
        uniq = function(metric, options)
          return aggregate(metric, "uniq", options and options.by)
        end,
      },
    },
    {
      name = "typeql.aggregate_number",
      methods = {
        sum = function(metric, options)
          return aggregate(metric, "sum", options and options.by)
        end,
        avg = function(metric, options)
          return aggregate(metric, "avg", options and options.by)
        end,
      },
    },
    {
      name = "typeql.aggregate_boolean",
      methods = {
        sum = function(metric, options)
          return aggregate(metric, "sum", options and options.by)
        end,
      },
    },
    {
      name = "typeql.dimension",
      methods = {
        cube = cube,
        top = top,
      },
    },
    {
      name = "typeql.window",
      methods = { lag = lag, row_number = row_number },
    },
    {
      name = "typeql.record",
      methods = {
        metrics = metric_metrics,
        members = metric_members,
        descriptions = metric_descriptions,
        count = function(record, options)
          local state = get_state(record)
          local one = ensure_metric(1, state.project, state.source, types.number)
          return aggregate(one, "count", options and options.by)
        end,
        alias = row_alias,
        nest = row_nest,
      },
    },
    {
      name = "typeql.row_transform",
      methods = {
        filter = row_filter,
        assign = row_assign,
        rename = row_rename,
        drop = row_drop,
        select = row_select,
        describe = row_describe,
        materialized_as = row_materialized_as,
        materialization = row_materialization,
        reverse_binding = function(record)
          return get_state(record).project:_reverse_binding(get_state(record).plan)
        end,
        named = metric_named_at_callsite,
      },
    },
  } do result[item.name]=item end
  return result
end)()

return M
