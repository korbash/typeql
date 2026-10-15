-- Lua declaration labels over the Rust-owned formula and plan graph.
local metric=require('typeql.metric')
local graph=require('typeql.graph')
local native=require('typeql.native')
local sets=require('typeql.dimensions.set')
local json=require('typeql.json')
local M={}
function M.expression(expression)
  return native.request{operation='ir',method='expression',graph=graph.snapshot(nil,{expressions={expression},skip_grouping=true})}
end
function M.plan(plan)
  assert(metric.is_plan(plan),'plan IR expects a TypeQL row plan')
  return native.request{operation='ir',method='plan',plan=plan.id,graph=graph.snapshot(nil,{plan=plan,skip_grouping=true})}
end
function M.metric(value)
  assert(metric.is_metric(value),'metric IR expects a TypeQL metric')
  local state=metric.state(value)
  local expressions={}
  local function expression(e) if not e then return nil end;expressions[#expressions+1]=e;return #expressions end
  local descriptor={name=state.name,shape=state.shape,value_type=sets.name(state.type),expression=expression(state.expression),
    formula=expression(state.formula or state.expression),parents=json.array(),plan=state.plan and state.plan.id}
  if state.materialization then descriptor.materialization={database=state.materialization.database,table=state.materialization.table} end
  for _,parent in ipairs(state.parents or {}) do if metric.is_metric(parent) then
    local s=metric.state(parent);descriptor.parents[#descriptor.parents+1]={name=s.name,value_type=sets.name(s.type),expression=expression(s.expression)}
  end end
  if state.fields_ordered then
    descriptor.metrics=json.array()
    for i,field in ipairs(state.fields_ordered) do local s=metric.state(field)
      descriptor.metrics[i]={name=s.name,value_type=sets.name(s.type),description=s.doc,expression=expression(s.expression),unused=s.unused==true}
    end
  end
  return native.request{operation='ir',method='metric',metric=descriptor,
    graph=graph.snapshot(value,{expressions=expressions,allow_unused=true,skip_grouping=true})}
end
return M
