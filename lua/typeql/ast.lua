-- Formula handles. Node contents and transformations belong to the Rust arena.
local native=require('typeql.native')
local json=require('typeql.json')
local M={}
local ids=setmetatable({}, {__mode='k'})
local objects=setmetatable({}, {__mode='v'})
local originals=setmetatable({}, {__mode='k'})
local runtime=setmetatable({}, {__mode='v'})
local runtime_ids=setmetatable({}, {__mode='k'})
local runtime_serial=0
local canonical_sources=setmetatable({}, {__mode='k'})
local source_proxies=setmetatable({}, {__mode='k'})
local plans=setmetatable({}, {__mode='v'})
local plan_types=setmetatable({}, {__mode='v'})
local pins=setmetatable({}, {__mode='k'})
local labels=setmetatable({}, {__mode='k'})
local schema=native.request{operation='arena',method='schema'}
local function indexed(values) local out={};for _,key in ipairs(values) do out[key]=true end;return out end
local children,lists,sources=indexed(schema.children),indexed(schema.lists),indexed(schema.sources)
sources.source_type=true
local mt={__newindex=function() error('Rust formulas are immutable',2) end}
local function handle(value)
  local id=runtime_ids[value]
  if not id then runtime_serial=runtime_serial+1;id=runtime_serial;runtime_ids[value]=id;runtime[id]=value end
  return {_runtime=id}
end
function M.source(value)
  if type(value)=='table' and rawget(value,'tag')=='unit' then return {tag='unit'} end
  local id=canonical_sources[value]
  return id and {source_id=id} or handle(value)
end
function M.bind_runtime(value,id) runtime_ids[value]=id;runtime[id]=value end
function M.restore_target(value,plan)
  M.register_plan(plan,value)
  M.bind_target(value,plan)
end
-- Source snapshots track their actual shallow declaration and child snapshots.
-- Plans currently have a creation version, so version alone is insufficient:
-- conditions, grouping dimensions and child sources can change in place.
local source_descriptions=setmetatable({}, {__mode='k'})
function M.end_command()
  source_descriptions=setmetatable({}, {__mode='k'})
end
local sent_runtime=native.transmissions('k')
local sent_keys=native.transmissions('v')
local source_serial=0
local source_lists={'alternatives','branches'}
local empty_source_items={}
function M.read_sources(fn,...)
  return fn(...)
end
local function source_key(data)
  return data.tag=='unit' and 'unit' or data.id and ('plan:'..data.id) or data.key or 'unknown'
end
local function source_entry(source,active,memo)
  local canonical=canonical_sources[source]
  if canonical then return {canonical=canonical,source=source,handle={source_id=canonical}} end
  if source._typeql_plan and plans[source.id] then source=plans[source.id] end
  if memo[source] then return memo[source] end
  if active[source] then error('cyclic runtime source declaration',2) end
  active[source]=true
  local cached=source_descriptions[source]
  local input=source.input and source_entry(source.input,active,memo)
  local tag=source._typeql_plan and 'plan' or source.tag
  local id=source._typeql_plan and source.id or nil
  local same=cached and cached.version==source._version and cached.data.tag==tag
    and cached.data.id==id and cached.data.key==source.key
    and cached.data.dependency_tag==source.tag and cached.input==input
  local children={}
  for _,name in ipairs(source_lists) do
    local items=source[name]
    local entries=items and {} or empty_source_items
    for i,child in ipairs(items or empty_source_items) do entries[i]=source_entry(child,active,memo) end
    children[name]=entries
    local previous=cached and cached[name] or empty_source_items
    if #entries~=#previous then same=false end
    for i,entry in ipairs(entries) do if previous[i]~=entry then same=false end end
  end
  local dimensions,conditions=source.dimensions or empty_source_items,source.conditions or empty_source_items
  local E=(#dimensions>0 or #conditions>0) and require('typeql.metric')
  if cached then
    if #(cached.data.dimensions or {})~=#dimensions or #(cached.data.conditions or {})~=#conditions then same=false end
    for i,metric in ipairs(dimensions) do local state=E.state(metric)
      if (cached.data.dimension_metrics or {})[i]~=state.native_id
        or (cached.data.dimensions or {})[i]~=M.id(state.expression) then same=false end
    end
    for i,metric in ipairs(conditions) do if (cached.data.conditions or {})[i]~=E.state(metric).native_id then same=false end end
    if cached.data.dimension_filter~=(source.dimension_filter and M.id(source.dimension_filter)) then same=false end
  end
  active[source]=nil
  if same then memo[source]=cached;return cached end
  local data={tag=tag,id=id,key=source.key,dependency_tag=source.tag}
  if source.dimensions then
    data.dimensions=json.array();data.dimension_metrics=json.array()
    for i,metric in ipairs(dimensions) do local state=E.state(metric)
      data.dimensions[i]=M.id(state.expression);data.dimension_metrics[i]=state.native_id
    end
  end
  if source.conditions then
    data.conditions=json.array();for i,metric in ipairs(conditions) do data.conditions[i]=E.state(metric).native_id end
  end
  data.dimension_filter=source.dimension_filter and M.id(source.dimension_filter)
  source_serial=source_serial+1
  local h=handle(source);h._revision=source_serial
  local entry={data=data,input=input,alternatives=children.alternatives,branches=children.branches,
    version=source._version,handle=h,source=source}
  source_descriptions[source]=entry;memo[source]=entry
  return entry
end
local function expanded(entry)
  if entry.canonical then return native.request{operation='catalog',method='source_get',id=entry.canonical} end
  local out={};for k,v in pairs(entry.data) do out[k]=v end
  if entry.input then out.input=expanded(entry.input) end
  for _,name in ipairs(source_lists) do
    if #entry[name]>0 then out[name]=json.array();for i,child in ipairs(entry[name]) do out[name][i]=expanded(child) end end
  end
  return out
end
function M.source_revision(source)
  if canonical_sources[source] then return 0 end
  return source and source_entry(source,{},{}).handle._revision or 0
end
function M.describe_source(source)
  local id=canonical_sources[source]
  if id then return native.request{operation='catalog',method='source_get',id=id} end
  return expanded(source_entry(source,{},{}))
end
function M.prepare_source(source,force,batch)
  local id=canonical_sources[source]
  if id then return {source_id=id},batch and batch.updates or json.array(),batch and batch.entries or {} end
  local root=source_entry(source,{},{})
  local updates,entries,seen=batch and batch.updates or json.array(),batch and batch.entries or {},{}
  local current=batch and batch.current or sent_keys
  local function visit(entry)
    if entry.canonical then return end
    if seen[entry] then return end;seen[entry]=true
    if entry.input then visit(entry.input) end
    for _,name in ipairs(source_lists) do for _,child in ipairs(entry[name]) do visit(child) end end
    local key=source_key(entry.data)
    if force or sent_runtime[entry.source]~=entry or current[key]~=entry then
      local update={handle=entry.handle,data=entry.data,input=entry.input and entry.input.handle}
      for _,name in ipairs(source_lists) do
        if #entry[name]>0 then update[name]=json.array();for i,child in ipairs(entry[name]) do update[name][i]=child.handle end end
      end
      updates[#updates+1]=update;entries[#entries+1]=entry
      if batch then current[key]=entry end
    end
  end
  visit(root)
  return root.handle,updates,entries
end
function M.source_batch()
  return {updates=json.array(),entries={},current=setmetatable({}, {__index=sent_keys})}
end
function M.confirm_sources(entries)
  for _,entry in ipairs(entries) do
    if not source_proxies[entry.source] then canonical_sources[entry.source]=nil end
    sent_runtime[entry.source]=entry;sent_keys[source_key(entry.data)]=entry
  end
end
function M.runtime(id) return assert(runtime[id],'missing Lua declaration reference '..id) end
function M.forget_plan(id) plans[id]=nil end
function M.plan(id)
  if plans[id] then return plans[id] end
  local spec=native.request{operation='catalog',method='plan_get',id=id}
  local p={id=id,tag=spec.tag,name=spec.name,_typeql_plan=true,_version=1,_restored=true,schema={}}
  plans[id]=p
  for _,key in ipairs{'identity','fact_domain','table'} do if spec[key]~=json.null then p[key]=spec[key] end end
  for _,key in ipairs{'input','left','right','reverse'} do if spec[key]~=json.null then p[key]=M.plan(spec[key]) end end
  for i,child in ipairs(spec.branches) do p.branches=p.branches or {};p.branches[i]=M.plan(child) end
  for i,c in ipairs(spec.schema) do
    local t=require('typeql.dimensions.set').from_key(c.type_key)
    p.schema[i]={name=c.name,type=t,returns=c.nullable and require('typeql.dimensions.set').union(t,require('typeql.dimensions.set').Null) or t,
      unique=c.unique,nullable=c.nullable,unused=c.unused,doc=c.description~=json.null and c.description or nil,
      physical=c.physical~=json.null and c.physical or nil,formula=c.formula~=json.null and M.ref(c.formula,nil,{}) or nil}
  end
  p.rows=spec.rows;p.projections=spec.projections
  return p
end
function M.register_plan(plan,dtype)
  -- Saved sources delegate plan fields to this cache; caching the proxy loops.
  if source_proxies[plan] then plan=M.plan(plan.id) end
  plans[plan.id]=plan
  if dtype then plan_types[plan.id]=dtype end
end
local plans_by_type=setmetatable({}, {__mode='k'})
function M.begin_request()
  plans=setmetatable({}, {__mode='v'})
  plan_types=setmetatable({}, {__mode='v'})
  plans_by_type=setmetatable({}, {__mode='k'})
end
function M.update_plan(p)
  local E=require('typeql.metric')
  local S=require('typeql.dimensions.set')
  local out={id=p.id,tag=p.tag,name=p.name,identity=p.identity,fact_domain=p.fact_domain,table=p.table,schema=json.array()}
  for _,d in ipairs(p.schema or {}) do
    local state=d.metric and E.state(d.metric)
    local column={name=d.name,value_type=S.name(d.type),type_key=S.state(d.type).key,description=d.doc,
      nullable=d.nullable==true,unique=d.unique==true,unused=d.unused or state and state.unused,
      expression=state and M.id(state.expression),formula=M.id(d.formula or state and (state.formula or state.expression))}
    if d.physical then
      local v=d.physical
      column.physical={table=v.table,column=v.column,source_name=v.source_name,unique=v.unique,nullable=v.nullable,grain=v.grain}
    end
    out.schema[#out.schema+1]=column
    local dependents=plans_by_type[d.type] or setmetatable({}, {__mode='k'})
    plans_by_type[d.type]=dependents;dependents[p]=true
  end
  for _,name in ipairs{'input','left','right'} do if p[name] then out[name]=p[name].id end end
  if p.branches then out.branches=json.array();for i,v in ipairs(p.branches) do out.branches[i]=v.id end end
  if p.conditions then out.conditions=json.array();for i,v in ipairs(p.conditions) do out.conditions[i]=M.id(E.state(v).expression) end end
  if p.rows then out.rows=json.array();for i,row in ipairs(p.rows) do out.rows[i]=json.object(row) end end
  if p.projections then out.projections=json.object();for name,fields in pairs(p.projections) do out.projections[name]=json.object(fields) end end
  if p.result_source then out.result_source=M.describe_source(p.result_source) end
  if not p.id then
    local definition=p.tag=='model' or p.tag=='table' or p.tag=='values'
    p.id=native.identity('plan',{project=p._project_id,plan=out},definition)
    out.id=p.id;M.register_plan(p)
  end
  native.request{operation='catalog',method='register',plans=json.array{out}}
end
function M.update_type(t)
  for p in pairs(plans_by_type[t] or {}) do M.update_plan(p) end
end
function M.bind_target(value,plan)
  native.request{operation='catalog',method='target',runtime=handle(value)._runtime,plan=plan.id}
end
local decode
local function same_source_entry(entry,source)
  if not entry then return source==nil or source==json.null end
  if source==nil or source==json.null then return false end
  local function present(value) if value~=json.null then return value end end
  for _,key in ipairs{'tag','id','key','dependency_tag','dimension_filter'} do
    if present(entry.data[key])~=present(source[key]) then return false end
  end
  for _,key in ipairs{'dimensions','dimension_metrics','conditions'} do
    local left,right=entry.data[key] or {},source[key] or {}
    if #left~=#right then return false end
    for i,id in ipairs(left) do if id~=right[i] then return false end end
  end
  if not same_source_entry(entry.input,source.input) then return false end
  for _,key in ipairs(source_lists) do
    local left,right=entry[key] or {},source[key] or {}
    if #left~=#right then return false end
    for i,child in ipairs(left) do if not same_source_entry(child,right[i]) then return false end end
  end
  return true
end
local function decode_source(s)
  if s.source_id then return M.source_from_id(s.source_id) end
  if s._runtime then return M.runtime(s._runtime) end
  if s.tag=='plan' then return M.plan(s.id) end
  if s.tag=='unit' then return require('typeql.metric').unit_source() end
  local current=type(s.key)=='string' and sent_keys[s.key]
  if current and same_source_entry(current,s) then return current.source end
  local out={tag=s.tag,key=s.key,input=s.input and s.input~=json.null and decode_source(s.input) or nil}
  if s.dimensions then out.dimensions={};for i,id in ipairs(s.dimensions) do
    local metric=require('typeql.metric')
    local metric_id=s.dimension_metrics and s.dimension_metrics[i]
    out.dimensions[i]=metric_id and metric_id~=json.null and metric.from_engine(metric_id) or metric.from_expression(M.ref(id))
  end end
  if s.conditions and #s.conditions>0 then
    out.conditions={};for i,id in ipairs(s.conditions) do out.conditions[i]=require('typeql.metric').from_engine(id) end
  end
  for _,key in ipairs(source_lists) do
    if s[key] and #s[key]>0 then out[key]={};for i,child in ipairs(s[key]) do out[key][i]=decode_source(child) end end
  end
  if s.dimension_filter and s.dimension_filter~=json.null then out.dimension_filter=M.ref(s.dimension_filter) end
  return out
end
function M.decode_source(source,id)
  local value=decode_source(source)
  if id then canonical_sources[value]=id end
  return value
end
-- A saved source is a row ID, not a decoded source tree. Property access reads
-- one row; child links stay IDs until the operation actually follows them.
function M.source_from_id(id)
  local record=native.request{operation='catalog',method='source_node',id=id}
  if record.data.tag=='plan' then local plan=M.plan(record.data.id);canonical_sources[plan]=id;return plan end
  if record.data.tag=='unit' then return require('typeql.metric').unit_source() end
  local value={}
  source_proxies[value]=true
  local function read()
    return native.request{operation='catalog',method='source_node',id=id}
  end
  local function field(record,key)
    local data=record.data
    if data.tag=='plan' then return M.plan(data.id)[key] end
    if data.tag=='unit' then return require('typeql.metric').unit_source()[key] end
    if key=='input' then return record.input~=json.null and M.source_from_id(record.input) or nil end
    if key=='alternatives' or key=='branches' then
      local out={};for i,child in ipairs(record[key] or {}) do out[i]=M.source_from_id(child) end
      return #out>0 and out or nil
    end
    if key=='dimensions' then
      local out={};for i,expression in ipairs(data.dimensions or {}) do
        local metric=data.dimension_metrics and data.dimension_metrics[i]
        out[i]=metric and metric~=json.null and require('typeql.metric').from_engine(metric)
          or require('typeql.metric').from_expression(M.ref(expression))
      end
      return #out>0 and out or nil
    end
    if key=='conditions' then
      local out={};for i,metric in ipairs(data.conditions or {}) do out[i]=require('typeql.metric').from_engine(metric) end
      return #out>0 and out or nil
    end
    if key=='dimension_filter' then return data.dimension_filter~=json.null and data.dimension_filter and M.ref(data.dimension_filter) or nil end
    if data[key]~=json.null then return data[key] end
  end
  local function materialize()
    local record=read()
    local out={}
    if record.data.tag=='plan' then for key,item in pairs(M.plan(record.data.id)) do out[key]=item end
    else
      for key in pairs(record.data) do local item=field(record,key);if item~=nil then out[key]=item end end
      for _,key in ipairs{'input','alternatives','branches'} do out[key]=field(record,key) end
    end
    return out
  end
  setmetatable(value,{
    __index=function(_,key) return field(read(),key) end,
    __pairs=function() return pairs(materialize()) end,
    __newindex=function(_,key,item)
      local out=materialize()
      setmetatable(value,nil);canonical_sources[value]=nil;source_proxies[value]=nil
      for name,child in pairs(out) do rawset(value,name,child) end
      rawset(value,key,item)
    end,
  })
  canonical_sources[value]=id
  return value
end
decode=function(key,value,node)
  if value==json.null then return nil end
  if key=='plan' then return M.plan(value) end
  if sources[key] then return decode_source(value) end
  if children[key] or key=='value' and node.tag~='literal' and type(value)=='number' then return M.ref(value) end
  if lists[key] then local out={};for i,id in ipairs(value) do out[i]=M.ref(id) end;return out end
  if key=='branches' then local out={};for i,b in ipairs(value) do out[i]={when=M.ref(b.when),then_value=M.ref(b.then_value)} end;return out end
  if key=='named_fields' then local out={};for i,f in ipairs(value) do out[i]={name=f.name,value=M.ref(f.value)} end;return out end
  return value
end
function M.ref(id,node,keep)
  if objects[id] then return objects[id] end
  local value=setmetatable({},mt);ids[value]=id;objects[id]=value
  if not node and keep~=nil then
    pins[value]=keep;labels[value]={}
    return value
  end
  node=node or native.request{operation='arena',method='get',id=id}
  local supplied=keep~=nil
  keep=keep or {};pins[value]=keep
  local scalars={};labels[value]=scalars
  for key,item in pairs(node) do
    if type(item)~='table' and not children[key] and (key~='value' or node.tag=='literal') then scalars[key]=item end
    if not supplied and (key~='source_type' or item._runtime) then
      if item~=json.null then local decoded=decode(key,item,node);if type(decoded)=='table' then keep[#keep+1]=decoded end end
    end
  end
  return value
end
mt.__index=function(value,key)
  local id=ids[value]
  local field=labels[value][key]
  if field==nil then field=native.request{operation='arena',method='get',id=id,field=key,source_refs=true} end
  if key=='source_type' and field==json.null then
    local plan=native.request{operation='arena',method='get',id=id,field='target_plan'}
    return plan~=json.null and plan_types[plan] or nil
  end
  local tag=labels[value].tag
  if not tag and key=='value' then tag=native.request{operation='arena',method='get',id=id,field='tag'} end
  return decode(key,field,{tag=tag})
end
mt.__pairs=function(value)
  local node=native.request{operation='arena',method='get',id=ids[value]}
  local out={};for key,item in pairs(node) do out[key]=decode(key,item,node) end
  return pairs(out)
end
function M.id(expression) return expression and (ids[expression] or ids[M.intern(expression)]) end
function M.prepare(expression,keep,batch)
  if not expression then return nil end
  keep=keep or {}
  if ids[expression] then keep[#keep+1]=expression;return ids[expression] end
  if originals[expression] then return ids[originals[expression]] end
  local node={}
  for key,value in pairs(expression) do
    if key=='plan' then keep[#keep+1]=value;M.register_plan(value);node[key]=value.id
    elseif sources[key] then
      keep[#keep+1]=value
      if key=='source_type' then node[key]=handle(value)
      else node[key]=M.prepare_source(value,false,assert(batch,'formula source batch is required')) end
    elseif children[key] or key=='value' and expression.tag~='literal' and type(value)=='table' and value.tag then node[key]=M.prepare(value,keep,batch)
    elseif lists[key] then node[key]=json.array();for i,child in ipairs(value) do node[key][i]=M.prepare(child,keep,batch) end
    elseif key=='branches' then node[key]=json.array();for i,b in ipairs(value) do node[key][i]={when=M.prepare(b.when,keep,batch),then_value=M.prepare(b.then_value,keep,batch)} end
    elseif key=='named_fields' then node[key]=json.array();for i,f in ipairs(value) do node[key][i]={name=f.name,value=M.prepare(f.value,keep,batch)} end
    elseif key=='value' and type(value)=='number' and (value~=value or math.abs(value)==math.huge) then node.nonfinite=true
    else node[key]=value end
  end
  return node
end
function M.intern(expression)
  if not expression or ids[expression] then return expression end
  if originals[expression] then return originals[expression] end
  local keep={}
  local batch=M.source_batch()
  local result=native.request{operation='arena',method='put',node=M.prepare(expression,keep,batch),source_updates=batch.updates,describe=true}
  M.confirm_sources(batch.entries)
  local value=M.ref(result.id,result.node,keep)
  originals[expression]=value;return value
end

return M
