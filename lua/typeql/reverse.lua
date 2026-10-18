-- Adapter: invoke a user Lua builder and materialize Rust-selected formulas.
local metric=require('typeql.metric')
local graph=require('typeql.graph')
local native=require('typeql.native')
local fields=require('typeql.fields')
local json=require('typeql.json')
local M={}
local function snapshot(values)
  return graph.snapshot(nil,{metrics=values,project=metric.state(values[1]).project,allow_unused=true,skip_grouping=true})
end
function M.build(target,physical,builder)
  local named=type(physical)=='table' and not metric.is_metric(physical)
  local names,sources={},{}
  if named then
    for name in pairs(physical) do names[#names+1]=name end
    table.sort(names)
    for i,name in ipairs(names) do sources[i]=physical[name] end
  elseif metric.is_metric(physical) then sources[1]=physical end
  local values={target}
  for _,source in ipairs(sources) do values[#values+1]=source end
  local prepared=native.request{operation='reverse',method='prepare',graph=snapshot(values),
    builder_valid=type(builder)=='function' or not named and builder==nil}
  local mode=builder==nil and 'auto' or 'manual'
  local label=(mode=='auto' and 'auto_reverse_from ' or 'reverse_from ')..metric.state(target).name..' from '..
    (named and table.concat(names,', ') or metric.state(physical).name)
  local reads,input={},{}
  for i,source in ipairs(sources) do
    reads[i]=prepared.sources[i].finite and source or metric.materialization_read(source)
    if named then input[names[i]]=reads[i] end
  end
  local read=reads[1]
  local restored
  if builder then
    restored=builder(named and input or read)
    if not metric.is_metric(restored) then
      if type(restored)~='table' then error(label..': reverse formula must return a model or field map',2) end
      restored=metric.derive_model(read,restored)
    end
  elseif prepared.sources[1].finite then restored=read
  else
    local values={target,physical,read}
    local inverses=json.array()
    for _,entry in ipairs(require('typeql.dimensions.core').inverse_catalog(metric.state(target).project)) do
      values[#values+1]=entry.key;local key=#values
      values[#values+1]=entry.value
      inverses[#inverses+1]={name=entry.name,key=key,value=#values}
    end
    local packet=snapshot(values)
    local result=native.request{operation='reverse',method='automatic',graph=packet,label=label,inverses=inverses}
    local items={};local originals=metric.state(target).field_map
    for _,entry in ipairs(result.fields) do items[#items+1]={entry.name,metric.reverse_expression(originals[entry.name],read,require('typeql.ast').ref(entry.expression))} end
    restored=metric.derive_model(read,fields.new(items))
  end
  local state=metric.state(restored)
  if state.shape=='row' and state.plan==nil then restored=metric.result_model(restored) end
  local validation={target,restored}
  for _,source in ipairs(reads) do validation[#validation+1]=source end
  local result=native.request{operation='reverse',method='validate',graph=snapshot(validation),label=label}
  local selected={};local actual=metric.state(restored).field_map
  for _,name in ipairs(result.fields) do selected[#selected+1]={name,actual[name]} end
  return {mode=mode,target=target,from=physical,model=metric.derive_model(restored,fields.new(selected))}
end
return M
