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
  local values={target}
  if metric.is_metric(physical) then values[2]=physical end
  local prepared=native.request{operation='reverse',method='prepare',graph=snapshot(values),builder_valid=builder==nil or type(builder)=='function'}
  local mode=builder==nil and 'auto' or 'manual'
  local label=(mode=='auto' and 'auto_reverse_from ' or 'reverse_from ')..metric.state(target).name..' from '..metric.state(physical).name
  local read=prepared.finite and physical or metric.materialization_read(physical)
  local restored
  if builder then
    restored=builder(read)
    if not metric.is_metric(restored) then
      if type(restored)~='table' then error(label..': reverse formula must return a model or field map',2) end
      restored=metric.derive_model(read,restored)
    end
  elseif prepared.finite then restored=read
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
  local result=native.request{operation='reverse',method='validate',graph=snapshot{target,read,restored},label=label}
  local selected={};local actual=metric.state(restored).field_map
  for _,name in ipairs(result.fields) do selected[#selected+1]={name,actual[name]} end
  return {mode=mode,target=target,from=physical,model=metric.derive_model(restored,fields.new(selected))}
end
return M
