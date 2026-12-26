tq.set_default_namespace(tq.file_namespace('group_keys'))
local function model()
  local schema=tq.namespace('historical_rates')
  local rate_dimension,event_dimension=tq.dimension{key = tq.Number},tq.dimension{key = tq.Number}
  schema.Rate=rate_dimension
  schema.Event=event_dimension
  local Rate=rate_dimension:with_namespace(schema)
  local Event=event_dimension:with_namespace(schema)
  Rate.day = Rate.id.key[1]
  Rate:declare('value',tq.Number|nil)
  Event.identifier = Event.id.key[1]
  Event:declare('day',tq.Number|nil)
  local tables=tq.file_namespace('tables')
  local function bind(dimension,target,name,properties)
    local table=dimension:materialized_as{database='main',table=name}
    for i,property in ipairs(properties) do
      if i == 1 then table[property] = target.id.key[1]
      else table[property] = target[property] end
    end
    tables[name]=table
    target:require_storage{from = {tables[name]}}
  end
  bind(rate_dimension,Rate,'RateHistory',{'day','value'})
  bind(event_dimension,Event,'RateEvents',{'id','day'})
  local mapping=Rate.value:min{by=Rate.day}
  local empty=Rate:filter(Rate.day:lt(0)):with_namespace(schema)
  local empty_mapping=empty.value:min{by=empty.day}
  local filled=Event:with_namespace(tq.namespace('rates_lookup'))
  filled.identifier=Event.id.key[1];filled.day=Event.day
  filled.previous=mapping:asof(Event.day)
  filled.filled=mapping:asof(Event.day,{fallback='next'})
  filled.exact=mapping:at(Event.day)
  filled.empty=empty_mapping:asof(Event.day,{fallback='next'})
  local renamed=Event:filter(Event.id.key[1]:gte(1))
  renamed.identifier=Event.id.key[1]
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
