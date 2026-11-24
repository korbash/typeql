-- Two tables store the parts of one logical event contract
-- (docs/reverse-sources.md). Each table states, in the forward direction, which
-- set it stores and which formula fills each column; Rust derives the recovery.
local tq=require('typeql')
local schema=tq.namespace('reverse_sources')
tq.use(schema)
local function literal(value) return tq.value(tq.String,value) end
schema.Event=tq.dimension()
local Event=schema.Event
local event=Event:with_namespace(schema)
-- The source literal splits the events into the parts stored by the tables.
event:declare('id',tq.product{source=literal('old')|literal('current'),native_id=tq.String},{inverse=true})
event:declare('time',tq.Time)
event:declare('amount',tq.Number)
event:declare('comment',tq.String|nil)
event:declare('enabled',tq.Bool|nil)
event.source=event.id.source
event.native_id=event.id.native_id

local dwh=tq.namespace('reverse_sources.dwh')
-- The old table stores the amount in hundredths: rule 5 inverts `* 100`.
local old=Event:filter(Event.id.source:eq('old')):materialized_as{database='DEFAULT',table='OldEvents',key={'LEGACY_ID'}}
old.LEGACY_ID=old.id.native_id
old.RECORDED_AT=old.time
old.UNITS=old.amount*100
old.NOTE=old.comment
old.ENABLED=old.enabled
dwh.OLD=old
local current=Event:filter(Event.id.source:eq('current')):materialized_as{database='DEFAULT',table='CurrentEvents',key={'EVENT_UUID'}}
current.EVENT_UUID=current.id.native_id
current.CREATED_AT=current.time
current.UNITS=current.amount
current.NOTE=current.comment
current.ENABLED=current.enabled
dwh.CURRENT=current
-- The parts are disjoint and cover Event: the source literal is given by the
-- filter of each part, the native id by its key column.
Event:from{dwh.OLD,dwh.CURRENT}

local output=tq.namespace('reverse_sources.output')
local query=Event:with_namespace(output)
query.identity_source=event.id.source;query.identity_id=event.id.native_id
query.source=event.source;query.native_id=event.native_id
query.time=event.time;query.amount=event.amount
query.comment=event.comment;query.enabled=event.enabled
return query
