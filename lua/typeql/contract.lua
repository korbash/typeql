-- One return contract, shared by declarations, schemas and navigation.
local sets=require('typeql.dimensions.set')
local M={}
local contracts=setmetatable({}, {__mode="k"})
function M.metric(returns,options)
  if returns==nil then returns=sets.Null end
  assert(sets.is(returns),'metric return must be a dimension')
  if type(options)=='string' then options={doc=options} end
  options=options or {}
  assert(type(options)=='table','metric options must be a table')
  local data={returns=returns,nullable=options.nullable==true,unique=options.unique==true,
    doc=options.doc,unused=options.unused==true,definition=options.definition}
  local function get(key)
    if key=='type' or key=='returns' and data.nullable then
      return key=='type' and sets.subtract(returns,sets.Null) or sets.union(returns,sets.Null)
    end
    if key~='nullable' then return data[key] end
  end
  local value=setmetatable({}, {__index=function(_,key)return get(key) end,
    __newindex=function()error('TypeQL metric contract is immutable',2) end,
    __pairs=function()local out={};for _,key in ipairs{'type','returns','unique','doc','unused','definition'}do out[key]=get(key) end;return pairs(out) end,__metatable=false})
  contracts[value]=data
  return value
end
function M.is_field(value) return contracts[value]~=nil end
return M
