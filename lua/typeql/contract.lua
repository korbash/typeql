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
  local data={returns=returns,nullable=options.nullable==true,unique=options.unique==true,
    doc=options.doc,unused=options.unused==true,definition=options.definition}
  local scalar
  local function get(key)
    if key=='type' or key=='returns' and data.nullable then
      scalar=scalar or results.scalar(returns,data.nullable)
      return scalar[key]
    end
    if key~='nullable' then return data[key] end
  end
  local value=setmetatable({}, {__index=function(_,key)return get(key) end,
    __newindex=function()error('TypeQL metric contract is immutable',2) end,
    __pairs=function()local out={};for _,key in ipairs{'type','returns','unique','doc','unused','definition'}do out[key]=get(key) end;return pairs(out) end,__metatable=false})
  contracts[value]=data;return value
end
function M.unused(returns,options)
  if type(options)=='string' then options={doc=options} end
  local spec=util.copy_map(options or {});spec.unused=true;return M.metric(returns,spec)
end
function M.declare(returns,options) return M.metric(returns,options) end
function M.is_field(value) return contracts[value]~=nil end
function M.declared(value) return assert(contracts[value],'expected metric contract') end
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
