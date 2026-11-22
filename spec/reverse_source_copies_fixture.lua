-- Explicit grouping distinguishes copies of one event from independent events
-- with the same external ID in different sources (spec.sql_suite).
local tq=require('typeql')
return function(label)
  local schema=tq.namespace(label)
  schema.Event=tq.dimension()
  local Event=schema.Event
  local event=Event:with_namespace(schema)
  event:declare('id',tq.String,{inverse=true})
  event:declare('amount',tq.Number)
  local storage=tq.namespace(label..'.storage')
  local physical=Event:with_namespace(storage)
  physical.native_id=event.id;physical.units=event.amount*100
  local source=physical:materialized_as{database='DEFAULT',table='EventCopies'}
  local decoded=tq.namespace(label..'.decoded')
  Event:with_namespace(schema):from(source,function(read)
    local raw=read:with_namespace(source.columns)
    local by=raw.native_id
    local events=by:image{'id'}
    events.amount=(raw.units/100):min{by=by}
    decoded:with_fields_in(decoded).Events=events
    return decoded.Events:with_namespace(decoded)
  end,{identity='id'})
  return Event
end
