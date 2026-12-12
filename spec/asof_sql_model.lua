tq.set_default_namespace(tq.file_namespace('group_keys'))
local function model()
  local schema=tq.namespace('historical_rates')
  local rate_dimension,event_dimension=tq.dimension(),tq.dimension()
  schema.Rate=rate_dimension
  schema.Event=event_dimension
  local Rate=rate_dimension:with_namespace(schema)
  local Event=event_dimension:with_namespace(schema)
  Rate:declare('day',tq.Number,{inverse=true})
  Rate:declare('value',tq.Number|nil)
  Event:declare('id',tq.Number,{inverse=true})
  Event:declare('day',tq.Number|nil)
  local tables=tq.file_namespace('tables')
  local function bind(dimension,target,name,properties)
    local table=dimension:materialized_as{database='main',table=name}
    for _,property in ipairs(properties) do table[property]=target[property] end
    tables[name]=table
    target:require_storage{from = {tables[name]}}
  end
  bind(rate_dimension,Rate,'RateHistory',{'day','value'})
  bind(event_dimension,Event,'RateEvents',{'id','day'})
  local mapping=Rate.value:min{by=Rate.day}
  local empty=Rate:filter(Rate.day:lt(0)):with_namespace(schema)
  local empty_mapping=empty.value:min{by=empty.day}
  local filled=Event:with_namespace(tq.namespace('rates_lookup'))
  filled.id=Event.id;filled.day=Event.day
  filled.previous=mapping:asof(Event.day)
  filled.filled=mapping:asof(Event.day,{fallback='next'})
  filled.exact=mapping:at(Event.day)
  filled.empty=empty_mapping:asof(Event.day,{fallback='next'})
  local renamed=Event:filter(Event.id:gte(1))
  renamed.id=Event.id
  renamed.rate=filled.filled
  local total=tq.Unit:with_namespace(tq.namespace('rates_aggregate'))
  total.total=filled.filled:sum()

  return {mapping=mapping,event=Event,queries={lookup=filled,renamed=renamed,aggregate=total}}
end
local selected=model()
local reports=tq.namespace('rates_reports')
reports.lookup=tq.namespace('historical_rates').Event
reports:with_fields_in(reports).renamed=selected.queries.renamed
reports.aggregate=tq.Unit
return selected.queries.lookup
