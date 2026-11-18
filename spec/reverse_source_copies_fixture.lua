-- Explicit grouping distinguishes copies of one event from independent events
-- with the same external ID in different sources (reverse_sources_fixture).
local tq=require('typeql')
return function(label)
  local schema=tq.namespace(label)
  schema.Event=tq.dimension(tq.String)
  local Event=schema.Event
  local event=Event.with_namespace(schema)
  event:declare('id',tq.String,{inverse=true})
  event:declare('amount',tq.Number)
  local storage=tq.namespace(label..'.storage')
  local physical=Event.with_namespace(storage)
  physical.native_id=event.id;physical.units=event.amount*100
  local source=physical:materialized_as{database='DEFAULT',table='EventCopies'}
  local decoded=tq.namespace(label..'.decoded')
  Event.with_namespace(schema):from(source,function(read)
    local raw=read.with_namespace(source.columns)
    local events=tq.defined(read:count{by=raw.native_id})
    local out=events.with_namespace(decoded)
    out.id=events:fact()
    out.amount=(raw.units/100):min{by=raw.native_id}
    return out
  end,{identity='id'})
  return Event
end
