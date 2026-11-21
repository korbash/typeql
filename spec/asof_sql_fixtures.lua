local tq = require('typeql')
tq.set_default_namespace(tq.file_namespace('group_keys'))
local null = require('typeql.json').null
local function model()
  local schema=tq.namespace('historical_rates')
  local rate_dimension,event_dimension=tq.dimension(tq.Number),tq.dimension(tq.Number)
  schema.Rate=rate_dimension
  schema.Event=event_dimension
  local Rate=rate_dimension.with_namespace(schema)
  local Event=event_dimension.with_namespace(schema)
  Rate:declare('day',tq.Number,{inverse=true})
  Rate:declare('value',tq.Number|nil)
  Event:declare('id',tq.Number,{inverse=true})
  Event:declare('day',tq.Number|nil)
  local function bind(target,name,identity,properties)
    local table=target:materialized_as{database='main',table=name}
    local decoded=tq.file_namespace(name)
    target:from(table,function(read)
      local raw=read.with_namespace(table.columns)
      local out=read.with_namespace(decoded)
      for _,property in ipairs(properties) do out[property]=raw[property] end
      return out
    end,{identity=identity})
  end
  bind(Rate,'RateHistory','day',{'day','value'})
  bind(Event,'RateEvents','id',{'id','day'})
  local mapping=Rate.value:min{by={day=Rate.day}}
  local empty=Rate:filter(Rate.day:lt(0)).with_namespace(schema)
  local empty_mapping=empty.value:min{by={empty_day=empty.day}}
  local filled=Event.with_namespace(tq.file_namespace('lookup'))
  filled.id=Event.id;filled.day=Event.day
  filled.previous=mapping:asof(Event.day)
  filled.filled=mapping:asof(Event.day,{fallback='next'})
  filled.exact=mapping:at(Event.day)
  filled.empty=empty_mapping:asof(Event.day,{fallback='next'})
  local renamed=Event:filter(Event.id:gte(1)).with_namespace(tq.file_namespace('renamed'))
  renamed.id=Event.id
  renamed.rate=filled.filled
  local total=tq.Unit.with_namespace(tq.file_namespace('aggregate'))
  total.total=filled.filled:sum()

  return {mapping=mapping,event=Event,queries={lookup=filled,renamed=renamed,aggregate=total}}
end

return {
  model=model,
  rows={rates={{day=1,value=0},{day=2},{day=4,value=40},{day=6,value=60}},
      events={{id=1,day=0},{id=2,day=1},{id=3,day=2},{id=4,day=3},
        {id=5,day=4},{id=6,day=5},{id=7,day=8},{id=8},{id=9,day=5}}},
    expected={lookup={
      {1,0,null,0,null,null},{2,1,0,0,0,null},{3,2,0,0,null,null},
      {4,3,0,0,null,null},{5,4,40,40,40,null},{6,5,40,40,null,null},
      {7,8,60,60,null,null},{8,null,null,null,null,null},{9,5,40,40,null,null},
    },renamed={{1,0},{2,0},{3,0},{4,0},{5,40},{6,40},{7,60},{8,null},{9,40}},aggregate={{180}}}
}
