-- Lua syntax and scope adapters. Declarations and plans share dimension handles.
local sets = require('typeql.dimensions.set')
local scope = require('typeql.dimensions.scope')
local native = require('typeql.native')
local M = {sets=sets,scope=scope}
local ds=setmetatable({}, {__mode='k'})
local es=setmetatable({}, {__mode='k'})
local facts=setmetatable({}, {__mode='k'})
local expr_mt, decl_mt={__metatable=false},{__metatable=false}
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
function M.symbol_expression()
  local value=setmetatable({},expr_mt)
  es[value]={}
  return value
end
function M.is(x) return sets.is(x) or M.is_expr(x) end
-- Values have no row domain until a declaration or a peer supplies one.
function M.expression(value)
  if M.is(value) then return value end
  local fact=facts[value]
  if fact and fact.expression then return fact.expression end
  return require('typeql.runtime.declarations').literal(value)
end
function M.product(...)
  local declarations=require('typeql.runtime.declarations')
  if select('#',...)==1 then return declarations.named_product(...) end
  return declarations.positional_product(...)
end
local fact_mt={__newindex=function() error('facts are immutable',2) end,__metatable=false}
fact_mt.__tostring=function(x) return rawequal(x,M.unit) and 'unit' or (sets.name(facts[x].type)..'('..tostring(facts[x].value)..')') end
function M.value(dtype,value)
  return require('typeql.runtime.declarations').value(dtype,value)
end
function M.typed_fact(dtype,value,expression)
  local fact=setmetatable({},fact_mt)
  facts[fact]={type=dtype,value=value,annotated=true,expression=expression}
  return fact
end
function M.recorded_fact(dtype,value,unit,annotated)
  if unit then return M.unit end
  if value==nil and not annotated then return nil end
  local fact=setmetatable({},fact_mt)
  facts[fact]={type=dtype,value=value,annotated=annotated}
  return fact
end
M.unit=setmetatable({},fact_mt)
facts[M.unit]={type=sets.Unit,unit=true}

local methods={}
function M.witness(value)
  return require('typeql.runtime.declarations').witness(value)
end
function methods.image(receiver,site,dimension,...)
  return require('typeql.runtime.declarations').image(receiver,site,dimension,...)
end
---Return the keys whose last state in this history or filtered slice is live.
---@return table
function methods.current(receiver,site,_,...)
  return require('typeql.runtime.declarations').current(receiver,site,select('#',...))
end
---Return the keys known from this complete history and direct history references.
---@return table
function methods.known(receiver,site,_,...)
  return require('typeql.runtime.declarations').known(receiver,site,select('#',...))
end
function methods.require_storage(receiver,site,_,...)
  return require('typeql.runtime.declarations').require_storage(receiver,site,...)
end
function methods.with_inverse(receiver,site,dimension,inverse,...)
  return require('typeql.runtime.declarations').with_inverse(receiver,site,dimension,inverse,select('#',...))
end
function methods.inverse_value(_,site)
  return require('typeql.runtime.declarations').invalid('inverse_value is not part of the API',site.location)
end
-- Column formulas read metrics in the file scope of the table.
local materialized_as=require('typeql.native').file_access(function(path,receiver,storage,site)
  if type(path)=='table' then return require('typeql.runtime.declarations').invalid(path.message,path.site) end
  return require('typeql.runtime.declarations').materialized_as(receiver,storage,site)
end,'materialized_as')
---@class TypeQLTableAddress
---@field database string
---@field table string

---@class TypeQLChanges
---@field input TypeQLTableAddress One table with the documents of all state branches, including deletions.

---@class TypeQLDocumentKeys
---@field keys table<string, string> Logical role paths mapped to physical JSON key identifiers.

---@class TypeQLDocumentFormat : TypeQLDocumentKeys
---@field storage? 'text'|'variant' Only on unmanaged tables.

---@class TypeQLHistoryInput : TypeQLChanges
---@field json? {params: TypeQLDocumentKeys} Document keys that differ from the field names.

---@class TypeQLRefresh
---@field mode 'full'|'incremental'
---@field every? table Positive tq.minutes(n) or tq.hours(n) between successful runs.

---@class TypeQLMaterialization : TypeQLTableAddress
---@field key? string[] Physical row key.
---@field optional? boolean Only available for unmanaged tables.
---@field json? table<string, 'text'|'variant'|TypeQLDocumentFormat> Physical formats and object keys by column. Managed storage permits only keys.
---@field max_lag? table Non-negative end-to-end delay, independent of refresh.every.
---@field view? boolean Migration only. Resolve an existing logical binding inline.
---@field changes? TypeQLChanges Accept batches for a complete history. Excludes refresh.
---@field refresh? TypeQLRefresh Compute from formulas. Excludes changes.

---@param storage TypeQLMaterialization
function methods.materialized_as(receiver,site,_,storage)
  return materialized_as(receiver,storage,site)
end
---Bind one input of the fixed format. Only its key columns need equations. No output table is requested.
---@param contract TypeQLHistoryInput
function methods.changes(receiver,site,_,contract)
  return materialized_as(receiver,{changes=contract,view=true},site)
end

local publish=require('typeql.native').file_access(function(path,receiver,name,value,site)
  if type(path)=='table' then return require('typeql.runtime.declarations').invalid(path.message,path.site) end
  local q=qualified[receiver];local domain=q and q.receiver or receiver
  return require('typeql.runtime.declarations').publish_metric(domain,name,value,q and q.namespace,path,q~=nil,site)
end,'publishing a metric')

---@class TypeQLDeclareOptions
---@field when? table|boolean Symbolic Bool or Bool | nil predicate on this fact. The property is null unless true.
---@field from? string|table On family states, a JSON key or a direct projection of the stable key. The default is the field name.
---@field inverse? boolean Promise a total injective property. Cannot be true with when.
---@field key? boolean Choose this total injective property as the local key of an independent root.
---@field doc? string Documentation for this property.

---@param name string
---@param dtype table Result type required when the predicate holds.
---@param options? TypeQLDeclareOptions
function methods.declare(receiver,site,_,name,dtype,options)
  local q=qualified[receiver];local domain=q and q.receiver or receiver
  return require('typeql.runtime.declarations').declare(domain,name,dtype,options,q and q.namespace,site,q~=nil)
end
function methods.with_namespace(receiver,site,dimension,namespace)
  receiver=M.qualified_receiver(receiver) or receiver
  local NS=require('typeql.namespaces')
  if not NS.state(namespace) then return require('typeql.runtime.declarations').invalid('expected a namespace or view') end
  local q
  if dimension then
    q=sets.qualified(receiver)
    ds[q]=ds[receiver]
  else
    local state=es[receiver]
    q=setmetatable({},state.domain and decl_mt or expr_mt)
    es[q]=state
  end
  qualified[q]={receiver=receiver,namespace=namespace}
  return q
end
-- Receiver revisions (including fields prepared on a local image) are
-- invocation-local. A qualified view must follow its copied receiver.
function M.detached_dimension(value,clone)
  local view=qualified[value]
  if view then return methods.with_namespace(clone(view.receiver),nil,true,clone(view.namespace)) end
  local declarations=require('typeql.runtime.declarations')
  local nominal=declarations.detached_nominal(value,clone)
  if nominal then return nominal end
  local result=sets.detached(value)
  ds[result]=ds[value]
  declarations.copy_capture(value,result)
  return result
end
function M.publish(receiver,name,value,site) return publish(receiver,name,value,site) end
function M.member(receiver,key)
  local namespace=M.qualified_namespace(receiver)
  local scope=namespace and require('typeql.namespaces').state(namespace)
  return require('typeql.runtime.declarations').member(receiver,key,scope)
end
function M.invoke_method(receiver,site,args)
  if M.is_value(receiver) then receiver=M.expression(receiver) end
  local adapter,dimension=native.method_construction(site.name,sets.is(receiver))
  if adapter then return methods[adapter](receiver,site,dimension,table.unpack(args,1,args.n)) end
  return require('typeql.runtime.declarations').builtin(receiver,site,args,dimension)
end
sets.lookup=M.member
fact_mt.__index=M.member
expr_mt.__index=M.member
expr_mt.__tostring=function() return '<symbolic metric>' end
expr_mt.__newindex=M.publish
decl_mt.__index=M.member
decl_mt.__tostring=function(x) return tostring(es[x].domain)..'.'..tostring(es[x].name) end
decl_mt.__newindex=expr_mt.__newindex
sets.install_operators(fact_mt,'fact')
for _,mt in ipairs{expr_mt,decl_mt} do
  sets.install_operators(mt,'metric')
  mt.__call=function(value,...) return require('typeql.runtime.declarations').call(value,...) end
end
function M.tuple(...) return require("typeql.runtime.declarations").tuple(...) end
return M
