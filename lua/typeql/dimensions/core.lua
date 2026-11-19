-- Lua syntax and scope adapters. Declarations and plans share dimension handles.
local sets = require('typeql.dimensions.set')
local scope = require('typeql.dimensions.scope')
local temporal = require('typeql.dimensions.temporal')
local M = {sets=sets,scope=scope}
local builtin_types,builtin_keys
local function builtin_inputs()
  if not builtin_types then
    builtin_types,builtin_keys={},{}
    for name,t in pairs(sets) do if sets.is(t) then builtin_types[#builtin_types+1]=t;builtin_keys[name]=sets.state(t).key end end
  end
  return builtin_types,builtin_keys
end

local ds=setmetatable({}, {__mode='k'})
local es=setmetatable({}, {__mode='k'})
local facts=setmetatable({}, {__mode='k'})
local expr_mt, decl_mt={},{}
local qualified=setmetatable({}, {__mode="k"})
function M.is_value(x) return type(x)=='table' and facts[x]~=nil end
function M.fact_state(x) return facts[x] end
function M.is_expr(x) return type(x)=='table' and es[x]~=nil end
function M.state(x) return assert(es[x] or ds[x],'expected a dimension or metric') end
function M.stored_owner(x) return ds[x] end
function M.qualified_namespace(x) return qualified[x] and qualified[x].namespace end
function M.qualified_receiver(x) return qualified[x] and qualified[x].receiver end
function M.symbol_dimension(value,state) ds[value]=state end
function M.symbol_declaration(state)
  local value=setmetatable({},decl_mt)
  es[value]=state
  return value
end
function M.symbol_expression(project)
  local value=setmetatable({},expr_mt)
  es[value]={project=project}
  return value
end
function M.is(x) return sets.is(x) or M.is_expr(x) end
-- Values have no row domain until a declaration or a peer supplies one.
function M.expression(value,project)
  if M.is(value) then return value end
  local fact=facts[value]
  if fact and fact.expression then return fact.expression end
  return require('typeql.runtime.declarations').literal(value,project)
end
local function owned(t)
  if ds[t] then return ds[t].project end
  local s=sets.state(t)
  local formula=rawget(s,'formula')
  if formula then return formula.left and owned(formula.left) or formula.right and owned(formula.right) end
  if s.parts then for _,v in ipairs(s.parts) do local p=owned(v); if p then return p end end end
end
sets.on_operation=function(op,t,a,b)
  local p=owned(a) or owned(b)
  if not p then return t end
  assert(not owned(a) or not owned(b) or owned(a)==owned(b),'set operands belong to different projects')
  if op=='product' or op=='union' then return t end
  ds[t]={type=t,project=p,operation=op,left=a,right=b}
  return t
end
function M.product(raw_fields)
  local entries=sets.product_entries(raw_fields)
  for _,entry in ipairs(entries) do assert(sets.is(entry.value),'product fields must be dimensions') end
  local binary=entries[1].value
  for i=2,#entries do binary=binary*entries[i].value end
  return sets.named_product(entries,binary)
end
local fact_mt={__newindex=function() error('facts are immutable',2) end}
fact_mt.__tostring=function(x) return rawequal(x,M.unit) and 'unit' or (sets.name(facts[x].type)..'('..tostring(facts[x].value)..')') end
fact_mt.__eq=function(a,b)
  if not facts[a] or not facts[b] then return false end
  require('typeql.native').require_inspection()
  local types,builtins=builtin_inputs()
  local left,right=facts[a],facts[b]
  return sets.request('fact_equal',left.type,right.type,{types=types,builtins=builtins,
    value=left.value,annotated=left.annotated,other_value=right.value,other_annotated=right.annotated})
end

function M.value(dtype,value)
  assert(sets.is(dtype),'value expects a dimension')
  if rawequal(dtype,sets.Unit) and value=='unit' then return M.unit end
  if rawequal(dtype,sets.Null) and value==nil then return nil end
  local fact=setmetatable({},fact_mt)
  local syntax={type=dtype,value=value,annotated=true}
  facts[fact]=syntax
  syntax.expression=require('typeql.runtime.declarations').literal(fact)
  return fact
end
function M.recorded_fact(dtype,value,unit,annotated)
  if value==nil and not annotated then return nil end
  if unit then return M.unit end
  local fact=setmetatable({},fact_mt)
  facts[fact]={type=dtype,value=value,annotated=annotated}
  return fact
end
M.unit=setmetatable({},fact_mt)
facts[M.unit]={type=sets.Unit,value='unit'}

local methods={}
function methods:keys(names)
  assert(type(names)=='table','keys expects a map of names to 1-based group key positions')
  for name in pairs(names) do assert(not methods[name],'group key conflicts with operation '..name) end
  local records=require('typeql.runtime.declarations')
  return records.call(records.member(self,'keys'),names)
end
function methods:filter(predicate)
  return require('typeql.runtime.declarations').builtin(self,'filter',{predicate})
end
function methods:fact()
  return require('typeql.runtime.declarations').support('fact',self)
end
-- Normalize a metric's support, never its truthiness. Bool false is defined.
function M.witness(value)
  if value==nil then return nil end
  if not M.is(value) then return M.unit end
  return require('typeql.runtime.declarations').support('witness',value)
end
function methods:defined()
  return require('typeql.runtime.declarations').support('defined',self)
end
function methods:from(physical,builder,options)
  return require("typeql.runtime.declarations").reverse(self,physical,builder,options)
end
methods.materialized_as=require('typeql.native').file_access(function(path,receiver,storage)
  return require('typeql.runtime.declarations').materialized_as(receiver,storage,path)
end)
local publish=require('typeql.native').file_access(function(path,receiver,name,value)
  local q=qualified[receiver];local domain=q and q.receiver or receiver
  return require('typeql.runtime.declarations').publish_metric(domain,name,value,q and q.namespace,path)
end)
local declare=require('typeql.native').file_access(function(path,receiver,name,dtype,options)
  local q=qualified[receiver];local domain=q and q.receiver or receiver
  return require('typeql.runtime.declarations').declare(domain,name,dtype,options,q and q.namespace,path)
end)
function methods:declare(name,dtype,options) return declare(self,name,dtype,options) end
function methods.with_namespace(receiver,namespace)
  local NS=require('typeql.namespaces');local ns=assert(NS.state(namespace),'expected a namespace or view')
  local q=setmetatable({}, {__index=function(_,key)
    if key=='declare' then return methods.declare end
    if key=='with_namespace' then return function(next) return methods.with_namespace(receiver,next) end end
    return methods[key] or require('typeql.runtime.declarations').member(receiver,key,nil,ns)
  end,__newindex=publish,__metatable=false})
  qualified[q]={receiver=receiver,namespace=namespace};sets.share_reference(q,receiver);ds[q]=ds[receiver];return q
end
function M.publish(receiver,name,value) return publish(receiver,name,value) end
local function member(receiver,key)
  assert(type(key)=='string','metric application uses receiver.name; receiver[metric] has been removed')
  if key=='with_namespace' then return function(ns) return methods.with_namespace(receiver,ns) end end
  local state=es[receiver]
  if state and rawget(state,'member_namespace') then
    return require('typeql.runtime.declarations').member(state.namespace_receiver,key,state.member_namespace)
  end
  return methods[key]
    or require('typeql.runtime.declarations').member(receiver,key)
end
sets.lookup=member
sets.apply=function() error('dimension calls have been removed; use value:is(dimension)',2) end
expr_mt.__index=member
expr_mt.__tostring=function(x)
  local state=es[x]
  local dtype=state and rawget(state,'type')
  return dtype and (sets.name(dtype)..'['..tostring(rawget(state,'source'))..']') or '<symbolic metric>'
end
expr_mt.__eq=function(a,b)
  return rawequal(a,b)
end
expr_mt.__newindex=M.publish
decl_mt.__index=member
decl_mt.__tostring=function(x) return sets.name(es[x].domain)..'.'..es[x].name end
decl_mt.__newindex=expr_mt.__newindex
decl_mt.__eq=expr_mt.__eq
for _,mt in ipairs{expr_mt,decl_mt} do
  for symbol,name in pairs{['+']='__add',['-']='__sub',['*']='__mul',['/']='__div',['..']='__concat'} do
    mt[name]=function(a,b) return require('typeql.runtime.declarations').binary(a,b,symbol) end
  end
  mt.__unm=function(value) return require('typeql.runtime.declarations').unary(value,'-') end
  mt.__call=function(value,...) return require('typeql.runtime.declarations').call(value,...) end
end
function M.pair(...) return require("typeql.runtime.declarations").product("pair",...) end
function M.tuple(...) return require("typeql.runtime.declarations").product("tuple",...) end
M.temporal=temporal
return M
