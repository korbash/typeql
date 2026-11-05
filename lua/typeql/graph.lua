-- Capture declaration/plan metadata. Rust closes the persistent formula graph.
local metric=require('typeql.metric')
local ast=require('typeql.ast')
local json=require('typeql.json')
local M={}
function M.snapshot(value,options)
  options=options or {}
  local state=options.plan and {source=options.plan,plan=options.plan,shape='row'} or value and metric.state(value) or {project=options.project}
  local graph={version=1,arena=true,plans=json.array(),plan_ids=json.array(),entries=json.array(),dialect=options.dialect or 'snowflake',export_grouping=true,
    shallow_plans=options.shallow_plans==true}
  local function expression(e) return ast.id(e) end
  local function plan(p) return p.id end
  local function source(s) return s and ast.describe_source(s) or {tag='unit'} end
  local function append(v,prefix)
    local s=metric.state(v)
    if s.unused and not options.allow_unused then error('model field '..(s.name or '<anonymous>')..' is marked unused',2) end
    if s.shape=='scalar' then graph.entries[#graph.entries+1]={name=prefix or 'value',expression=expression(s.expression)}
    else for _,child in ipairs(s.fields_ordered or {}) do local name=metric.state(child).name;append(child,prefix and prefix..'__'..name or name) end end
  end
  if value then append(value) end
  if options.expressions then graph.expression_roots=json.array();for i,e in ipairs(options.expressions) do graph.expression_roots[i]=expression(e) end end
  if options.metrics then
    graph.roots=json.array();local projects={};local types={}
    for i,v in ipairs(options.metrics) do
      local s=metric.state(v);if not projects[s.project] then projects[s.project]=i end
      local root={name=s.name,shape=s.shape,project=projects[s.project],plan=s.plan and plan(s.plan),source=source(s.source),
        materialization=s.materialization~=nil,fields=json.array(),unused=s.unused==true}
      for _,field in ipairs(s.shape=='scalar' and {v} or s.fields_ordered or {}) do
        local f=metric.state(field);local scalar=require('typeql.dimensions.set').scalar_result(f.returns or f.type)
        types[#types+1]=require('typeql.types').native_id(scalar.type)
        root.fields[#root.fields+1]={kind=require('typeql.types').state(scalar.type).kind,name=f.name,
          expression=expression(f.expression),formula=expression(f.formula or f.expression),type_id=types[#types],nullable=scalar.nullable,
          returns_name=require('typeql.dimensions.set').name(f.returns),unused=f.unused==true}
      end
      graph.roots[i]=root
    end
    require('typeql.types').analyze('sync',nil,nil,{values=json.array(types)})
  end
  for _,p in ipairs(options.referenced_plans or {}) do graph.plan_ids[#graph.plan_ids+1]=plan(p) end
  graph.source=source(state.source)
  if state.shape=='row' and state.plan and not state.is_result then graph.row_plan=plan(state.plan) end
  if not options.skip_grouping then
    local D=require('typeql.dimensions.core');local branches=D.group_branches(state.plan or state.source)
    if branches then graph.grouping={branches=json.array()};for _,b in ipairs(branches) do graph.grouping.branches[#graph.grouping.branches+1]={type={name=D.sets.name(b.type)},flags=b.flags} end end
  end
  for id,dtype in pairs(options.source_types or {}) do ast.register_plan(ast.plan(id),dtype) end
  return graph
end
return M
