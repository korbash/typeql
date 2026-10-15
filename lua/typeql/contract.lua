-- One return contract, shared by declarations, schemas and navigation.
local sets=require('typeql.dimensions.set')
local results=require('typeql.result_type')
local util=require('typeql.util')
local M={}
local contracts=setmetatable({}, {__mode='k'})
local bindings=setmetatable({}, {__mode='k'})
function M.metric(returns,options)
  assert(sets.is(returns),'metric return must be a dimension')
  if type(options)=='string' then options={doc=options} end
  options=options or {}
  assert(type(options)=='table','metric options must be a table')
  local scalar=results.scalar(returns,options.nullable==true)
  local value=util.freeze({type=scalar.type,returns=scalar.returns,unique=options.unique==true,
    doc=options.doc,unused=options.unused==true,definition=options.definition},'TypeQL metric contract')
  contracts[value]=true;return value
end
function M.unused(returns,options)
  if type(options)=='string' then options={doc=options} end
  local spec=util.copy_map(options or {});spec.unused=true;return M.metric(returns,spec)
end
function M.declare(returns,options) return M.metric(returns,options) end
function M.is_field(value) return contracts[value]==true end
function M.new(source,name,contract)
  if not M.is_field(contract) then contract=M.metric(contract) end
  local state={source_type=source,name=name,contract=contract}
  setmetatable(state,{__index=contract})
  local value=setmetatable({}, {__index=state,__newindex=function() error('metric references are immutable',2) end})
  bindings[value]=state;return value
end
function M.state(value) return assert(bindings[value],'expected metric navigation reference') end
function M.is_definition(value) return bindings[value]~=nil end
return M
