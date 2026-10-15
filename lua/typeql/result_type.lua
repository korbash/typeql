-- Results are dimensions, including unions with Null.
local sets=require('typeql.dimensions.set')
local M={}
local scalar_cache=setmetatable({}, {__mode="k"})
function M.is_one_of(value) return sets.is(value) and sets.state(value).tag=='union' end
function M.add_null(value) return sets.union(value,sets.Null) end
function M.is_nullable(value) return not sets.disjoint(value,sets.Null) end
function M.value_type(value) return M.scalar(value).type end
function M.scalar(value,nullable)
  assert(sets.is(value),'metric result must be a dimension')
  local mode=nullable==true and 'nullable' or 'scalar'
  local cache=scalar_cache[value]
  if cache and cache[mode] then return cache[mode] end
  local result=sets.request('scalar_result',value,nil,{add_null=nullable==true})
  local scalar={type=sets.from_key(result.type,result),returns=sets.from_key(result.returns,result),nullable=result.nullable}
  scalar_cache[value]=cache or {};scalar_cache[value][mode]=scalar
  return scalar
end
return M
