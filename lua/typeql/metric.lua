local fields_module = require("typeql.fields")
local contract = require("typeql.contract")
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
function M.symbol(value,project,syntax,failure)
  return put_state(value,setmetatable({project=project,syntax=syntax},{__index=function(_,key)
    if key=='syntax' then return nil end
    if failure then error(failure,2) end
    require('typeql.runtime.declarations').materialize(value)
    return get_state(value)[key]
  end}))
end
function M.raw_reference(project) return M.symbol(setmetatable({},metric_metatable),project) end
function M.adopt(value,id)
  put_state(value,get_state(native_metric(id)));remember_metric(value,get_state(value))
end
function M.detach(value) put_state(value,nil) end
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
    local scalar=sets.scalar_result(spec.type)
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
    state.nullable = sets.scalar_result(original.returns or original.type).nullable
  end
  return new_metric(state)
end


local readers={}
function M.invoke(value,name,...)
  if readers[name] then return readers[name](value,...) end
  local records=require('typeql.runtime.declarations')
  return records.call(records.member(value,name),...)
end
function M.binary(operator,left,right)
  return require('typeql.runtime.declarations').binary(left,right,operator)
end
function M.negate(value) return require('typeql.runtime.declarations').unary(value,'-') end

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
  if sets.scalar_result(parent_state.returns).nullable then
    return sets.union(returns,sets.Null)
  end
  return returns
end


local function metric_relation_value(parent, descriptor, property_name)
  local parent_state = get_state(parent)
  local target = descriptor.target
  local target_state = get_state(target)
  local by = descriptor.by
  local by_state = get_state(by)
  require('typeql.native').request{operation='metrics',method='relation_key',left_type=sets.state(parent_state.type).key,right_type=sets.state(by_state.type).key,
    same_project=parent_state.project==target_state.project and parent_state.project==by_state.project}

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


metric_metatable = {
  __call = function(value,...) return require('typeql.runtime.declarations').call(value,...) end,
  __index = function(self,key)
    return readers[key] or require('typeql.runtime.declarations').member(self,key)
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

function M.model(project,spec)
  return require('typeql.runtime.declarations').model(project,spec)
end

-- The dimension frontend checks set inclusion (or inserts a membership guard)
-- before this representation-preserving conversion.
function M.dimension_cast(value, value_type)
  local state = get_state(value)
  return clone(value, { returns = sets.scalar_result(value_type,
    sets.scalar_result(state.returns).nullable).returns })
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
  return require("typeql.runtime.declarations").reverse_read(get_state(record).project,nil,record,true)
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


function M.builtin_interface(metric,options)
  local state=metric and get_state(metric) or {type=assert(options.type),shape='scalar'}
  local packet={operation='operations',method='interface',shape=state.shape,type_query=sets.prepare('storage',state.type)}
  for key,value in pairs(options or {}) do if key~='type' then packet[key]=value end end
  local response=require('typeql.native').request(packet)
  if not metric then return response end
  for _,items in ipairs{response.functions,response.common_functions} do
    for i,item in ipairs(items) do
      item.binding=nil
      if item.kind=='function' then
        local name=item.name;item.call=function(...) return M.invoke(metric,name,...) end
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
  return require('typeql.runtime.declarations').builtin(arguments[1],'case',arguments)
end

readers={operations=metric_operations,metrics=metric_metrics,storage_fields=metric_storage_fields,
  members=metric_members,interface=metric_interface,descriptions=metric_descriptions,
  materialization=row_materialization,ir=function(value) return require('typeql.ir').metric(value) end,
  reverse_binding=function(value) local state=get_state(value);return state.project:_reverse_binding(state.plan) end}

return M
