-- Run each model in a fresh process: require caches must not hide construction.
local tq=require('typeql')
local native=require('typeql.native')
local json=require('typeql.json')
local name=assert(arg[1],'expected example module name')
local before=native.transport_totals()
native.construction_scope(function()
  native.model_factory(function()
    local value=require(name)
    if name=='spec.cube_support' then
      local rows=value('barrier_input')
      local by={day=rows.day:cube(),country=rows.country:cube()}
      local ns=tq.file_namespace('barrier_cube')
      tq.cube{namespace=ns,by=by,metrics={total=rows.amount:sum{by=by}}}
    end
  end)
end)
local after=native.transport_totals()
local methods=json.object()
for method,counts in pairs(after.methods) do
  local old=before.methods[method] or {0,0}
  if counts[1]~=old[1] then methods[method]=counts[1]-old[1] end
end
local barriers=after.construction_barriers-before.construction_barriers
print(json.encode{model=name,construction_barriers=barriers,methods=methods})
assert(barriers==0,'model construction queried semantics: '..json.encode(after.construction_methods))
