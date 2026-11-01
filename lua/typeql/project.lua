local metric = require("typeql.metric")
local contract = require("typeql.contract")
local model_reference = require("typeql.model_reference")
local result_type = require("typeql.result_type")
local types = require("typeql.types")
local util = require("typeql.util")

local M = {}

local put_state, get_state, maybe_state = util.new_state_store("TypeQL Project")

local methods = {}
local restored=setmetatable({}, {__mode='v'})
local metatable = {
  __index = function(self, key)
    local method = methods[key]
    if method ~= nil then
      return method
    end
    local state = get_state(self)
    if key == "name" or key == "dialect" then
      return state[key]
    end
    return nil
  end,
  __newindex = function()
    error("TypeQL Project is immutable", 2)
  end,
  __tostring = function(self)
    return "Project<" .. get_state(self).name .. ">"
  end,
  __metatable = false,
}


local function declaration_location()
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


function M.is_project(value)
  return type(value) == "table" and maybe_state(value) ~= nil
end
function M.restore(id,spec)
  if restored[id] then return restored[id] end
  assert(spec,'missing persisted project metadata '..tostring(id))
  local object=setmetatable({},metatable)
  put_state(object,{native_id=id,name=spec.name,dialect=spec.dialect,models={},materializations={},reverse_bindings={},restored=true})
  restored[id]=object
  return object
end
function M.from_engine(id) return restored[id] end


function M.new(spec)
  spec = spec or {}
  local object = setmetatable({}, metatable)
  local state = {
    name = spec.name or "typeql",
    dialect = spec.dialect or "snowflake",
    models = {},
    materializations = {},
    reverse_bindings = {},
  }
  local location=declaration_location() or {}
  local native=require('typeql.native')
  state.native_id=native.identity('project',{name=state.name,dialect=state.dialect,path=location.path,line=location.line})
  native.request{operation='storage',method='scope',id=state.native_id,selector='project:'..state.name,path=location.path}
  put_state(object, state)
  restored[state.native_id]=object

  return object
end

function methods:export(spec) return require('typeql.namespaces').export(self,spec) end
function methods:import_namespaces(spec) return require('typeql.namespaces').import_namespaces(self,spec) end
function methods:namespace(name)
  return require('typeql.namespaces').namespace(self,name)
end
function methods:describe_namespaces(spec)
  return require('typeql.namespaces').describe(self,spec)
end

function methods:dimension(name, representation)
  local d = require("typeql.dimensions.core")
  if type(name)=='table' and not d.sets.is(name) then return require('typeql.dimensions.schema').dimension(self,name) end
  if d.sets.is(name) then return d.adopt(self, name, representation) end
  return d.dimension(self, name, representation)
end

function methods:derive(spec)
  return require('typeql.dimensions.schema').derive(self,spec)
end
function methods:catalog(spec)
  return require('typeql.dimensions.schema').catalog(self,spec)
end

function methods:metrics(domain,spec)
  return require('typeql.dimensions.schema').metrics(self,domain,spec)
end
function methods:metric(domain, name, returns, options)
  return require("typeql.dimensions.core").declare(self, domain, name, returns, options)
end

function methods:values(name, dtype, values)
  return require("typeql.dimensions.core").values(self,name,dtype,values)
end

function methods:table(name, columns, storage)
  return require("typeql.dimensions.core").physical(self, name, columns, storage)
end


local replay_path,replay_names,replay_owner
local last_members={}
function M.replay_members() return last_members end
function M.reserve_export(scope,name,definition)
  if not replay_owner then return false end
  local key='exports:'..name
  local member_key=scope..':'..key
  assert(not replay_names[member_key],'duplicate namespace export '..name)
  require('typeql.native').request{operation='storage',method='project_member_reserve',project=scope,kind='exports',name=name,path=replay_path or definition.path,owner=replay_owner,replay=true}
  replay_names[member_key]={project=scope,key=key}
  return true
end
function M.replay(path,owner,callback,...)
  local previous,names,previous_owner=replay_path,replay_names,replay_owner;replay_path,replay_names,replay_owner=path,{},owner
  local result=table.pack(pcall(callback,...))
  last_members={};for _,member in pairs(replay_names) do last_members[#last_members+1]=member end
  replay_path,replay_names,replay_owner=previous,names,previous_owner
  if not result[1] then error(result[2],0) end
  return table.unpack(result,2,result.n)
end
local function reserve_member(project,kind,name,definition)
  definition=definition or require("typeql.dimensions.scope").location() or {}
  local state=get_state(project)
  local key=kind..':'..name
  local member_key=state.native_id..':'..key
  if not state.restored then assert(state[kind][name]==nil,'duplicate TypeQL '..kind..' '..name) end
  assert(not (replay_names and replay_names[member_key]),'duplicate TypeQL '..kind..' '..name)
  require('typeql.native').request{operation='storage',method='project_member_reserve',project=state.native_id,kind=kind,name=name,path=replay_path or definition.path,owner=replay_owner,replay=not state.restored or replay_path~=nil}
  if replay_names then replay_names[member_key]={project=state.native_id,key=key} end
end
local function member_changed(project,kind,name,value,definition)
  local definitions=package.loaded['typeql.runtime.definitions']
  if definitions then definitions.project_member_changed(project,kind,name,value,definition) end
end
function methods:_model(spec)
  local row=metric.model(self,spec)
  local state=get_state(self)
  reserve_member(self,'models',spec.name,spec.definition)
  state.models[spec.name]=row
  member_changed(self,'models',spec.name,row,spec.definition)
  return row
end
-- Build source plans using the declared dimension itself as the identity type.
function methods:_base(spec)
  local dimension=assert(spec.dimension,'source plan requires its dimension')
  local state=get_state(self)
  local identity=spec.identity_name or 'id'
  local representation=spec.identity
  if spec.one_of then
    representation=types.state(assert(model_reference.type_of(spec.one_of[1]))).base
  end
  types.configure(dimension,representation,{project=self})
  local declarations={}
  local sets=require('typeql.dimensions.set')
  local branches,dimensions=require('typeql.json').array(),{}
  for i,alternative in ipairs(spec.one_of or {}) do
    local dtype=assert(model_reference.type_of(alternative),'sum alternative requires a dimension')
    local fields=require('typeql.json').array()
    for _,name in ipairs(types.property_names(dtype)) do
      local field=contract.state(types.property(dtype,name))
      dimensions[#dimensions+1]=field.returns
      fields[#fields+1]={name=name,returns=sets.state(field.returns).key,unique=field.unique,unused=field.unused,doc=field.doc}
    end
    branches[i]=fields
  end
  if spec.one_of then
    local fields=sets.request('sum_fields',dimension,nil,{types=dimensions,branches=branches})
    for _,field in ipairs(fields) do
      declarations[field.name]=contract.declare(sets.from_key(field.type,fields),{unique=field.unique,unused=field.unused,doc=field.doc~=require('typeql.json').null and field.doc or nil})
    end
  end
  for name,contract in pairs(spec.metrics or {}) do declarations[name]=contract end
  for name,definition in pairs(declarations) do
    types.add_property(dimension,name,contract.new(dimension,name,definition))
  end
  local metrics={{identity,contract.metric(dimension,{unique=true})}}
  for _,name in ipairs(types.property_names(dimension)) do
    local field=contract.state(types.property(dimension,name))
    metrics[#metrics+1]={name,field.contract}
  end
  local row
  if spec.one_of then
    local branches={}
    for i,alternative in ipairs(spec.one_of) do
      local columns={{identity,metric.dimension_cast(alternative.fields[identity],dimension)}}
      local fields=metric.state(alternative).field_map
      for _,name in ipairs(types.property_names(dimension)) do
        local field=contract.state(types.property(dimension,name))
        columns[#columns+1]={name,fields[name] or alternative.fields[identity]:literal(nil,field.type)}
      end
      branches[i]=metric.derive_model(alternative,columns)
    end
    row=metric.one_of(branches,{name=spec.name,doc=spec.doc,definition=spec.definition})
    metric.state(row).plan.identity=identity
    require("typeql.ast").update_plan(metric.state(row).plan)
  else
    row=metric.model(self,{name=spec.name,identity=identity,metrics=metrics,doc=spec.doc,definition=spec.definition})
  end
  metric.register_base_model(row,dimension)
  reserve_member(self,'models',spec.name,spec.definition)
  state.models[spec.name]=row
  member_changed(self,'models',spec.name,row,spec.definition)
  return row
end

function methods:_register_materialization(name, value)
  local state = get_state(self)
  local definition=declaration_location() or {}
  reserve_member(self,"materializations",name,definition)
  state.materializations[name] = value
  member_changed(self,"materializations",name,value,definition)
  local definitions=package.loaded['typeql.runtime.definitions'];if definitions then definitions.model_changed() end
end


function methods:materializations()
  return util.copy_map(get_state(self).materializations)
end
function methods:_materialization(name) return get_state(self).materializations[name] end


function methods:_reverse_from(model, physical, builder)
  local state = get_state(self)
  local plan = metric.state(model).plan
  if state.reverse_bindings[plan] ~= nil then
    error("reverse_from is already registered for " .. metric.state(model).name, 2)
  end
  -- Build and validate before publishing, so failures leave the project intact.
  local binding = require("typeql.reverse").build(model, physical, builder)
  state.reverse_bindings[plan] = binding
  local definitions=package.loaded['typeql.runtime.definitions'];if definitions then definitions.model_changed() end
  require("typeql.native").request{operation="catalog",method="reverse",plan=plan.id,reverse=metric.state(binding.model).plan.id}
  return model
end


function methods:_reverse_binding(plan)
  local binding = get_state(self).reverse_bindings[plan]
  if not binding then return nil end
  local copy = util.copy_map(binding)
  if not metric.is_metric(copy.from) then copy.from = util.copy_map(copy.from) end
  return copy
end


function methods:reverse_bindings()
  local bindings = {}
  for _, binding in pairs(get_state(self).reverse_bindings) do
    bindings[#bindings + 1] = self:_reverse_binding(metric.state(binding.target).plan)
  end
  table.sort(bindings, function(left, right)
    return metric.state(left.target).name < metric.state(right.target).name
  end)
  return bindings
end


function methods:compile_sql(value)
  value=require("typeql.dimensions.core").unwrap(value)
  return require("typeql.compiler").compile(value, {
    dialect = get_state(self).dialect,
  })
end


function methods:compile(value)
  value=require("typeql.dimensions.core").unwrap(value)
  return require("typeql.compiler").query(value, {
    dialect = get_state(self).dialect,
  })
end


function methods:parameters(value)
  return require("typeql.compiler").parameters(require("typeql.dimensions.core").unwrap(value))
end


function M.state(project)
  return get_state(project)
end



return setmetatable(M, {
  __call = function(_, spec)
    return M.new(spec)
  end,
})
