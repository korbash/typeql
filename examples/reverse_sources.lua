-- Two explicitly selected stores restore one logical event contract.
local tq=require('typeql')
local schema=tq.namespace('reverse_sources')
tq.use(schema)
schema.Event=tq.dimension()
local Event=schema.Event
local event=Event:with_namespace(schema)
event:declare('id',tq.product{source=tq.String,native_id=tq.String},{inverse=true})
event:declare('source',tq.String)
event:declare('native_id',tq.String)
event:declare('time',tq.Time)
event:declare('amount',tq.Number)
event:declare('comment',tq.String|nil)
event:declare('enabled',tq.Bool|nil)
local old_columns=tq.namespace('reverse_sources.old_storage')
local old=Event:with_namespace(old_columns)
old.legacy_id=event.native_id;old.recorded_at=event.time
old.units=event.amount*100;old.note=event.comment;old.enabled=event.enabled
local current_columns=tq.namespace('reverse_sources.current_storage')
local current=Event:with_namespace(current_columns)
current.event_uuid=event.native_id;current.created_at=event.time
current.units=event.amount;current.note=event.comment;current.enabled=event.enabled
local Old=old:materialized_as{database='DEFAULT',table='OldEvents'}
local Current=current:materialized_as{database='DEFAULT',table='CurrentEvents'}
local old_decoded=tq.namespace('reverse_sources.old_decoded')
local current_decoded=tq.namespace('reverse_sources.current_decoded')
local decoded=tq.namespace('reverse_sources.decoded')
event:from({old=Old,current=Current},function(reads)
  local a=reads.old:with_namespace(Old.columns)
  local c=reads.current:with_namespace(Current.columns)
  local old=reads.old:with_namespace(old_decoded)
  old.id=tq.tuple{source='old',native_id=a.legacy_id}
  old.source='old';old.native_id=a.legacy_id;old.time=a.recorded_at
  old.amount=a.units/100;old.comment=a.note;old.enabled=a.enabled
  local current=reads.current:with_namespace(current_decoded)
  current.id=tq.tuple{source='current',native_id=c.event_uuid}
  current.source='current';current.native_id=c.event_uuid;current.time=c.created_at
  current.amount=c.units;current.comment=c.note;current.enabled=c.enabled
  local all=tq.one_of{reads.old,reads.current}
  local out=all:with_namespace(decoded)
  -- Shared metrics require explicit cases; union does not choose declarations.
  out.id=all:case{{all:is(reads.old),old.id},{all:is(reads.current),current.id}}
  out.source=all:case{{all:is(reads.old),old.source},{all:is(reads.current),current.source}}
  out.native_id=all:case{{all:is(reads.old),old.native_id},{all:is(reads.current),current.native_id}}
  out.time=all:case{{all:is(reads.old),old.time},{all:is(reads.current),current.time}}
  out.amount=all:case{{all:is(reads.old),old.amount},{all:is(reads.current),current.amount}}
  out.comment=all:case{{all:is(reads.old),old.comment},{all:is(reads.current),current.comment}}
  out.enabled=all:case{{all:is(reads.old),old.enabled},{all:is(reads.current),current.enabled}}
  return out
end,{identity='id'})
local output=tq.namespace('reverse_sources.output')
local query=Event:with_namespace(output)
query.identity_source=event.id.source;query.identity_id=event.id.native_id
query.source=event.source;query.native_id=event.native_id
query.time=event.time;query.amount=event.amount
query.comment=event.comment;query.enabled=event.enabled
return query
