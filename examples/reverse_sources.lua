-- step 5: retained physical/SQL fixture uses removed project/named-local/application syntax;
-- port its complete binding/query behavior through namespaces before re-enabling it.
-- Public API only. No database connection is needed to compile this model.
local tq = require('typeql')
local p = tq.project { name = 'reverse-sources' }
local Source = p:dimension { name = 'EventSource', one_of = {'old', 'current'} }
local Event = p:dimension {
  name = 'Event',
  identity = tq.product { source = Source, native_id = tq.String },
  metrics = {
    source = tq.returns(Source), native_id = tq.returns(tq.String),
    time = tq.returns(tq.Time), amount = tq.returns(tq.Number),
    comment = tq.returns(tq.String | tq.Null),
  },
}
local OldEvents = p:table('OldEvents', {
  legacy_id = Event.native_id, recorded_at = Event.time,
  units = Event.amount * 100, note = Event.comment,
})
local CurrentEvents = p:table('CurrentEvents', {
  event_uuid = Event.native_id, created_at = Event.time,
  units = Event.amount, note = Event.comment,
})

local function restore(read, source, id, time, amount)
  local origin = id:literal(source, Source)
  return read:assign {
    id = tq.tuple { source = origin, native_id = id }:as_type(Event),
    source = origin, native_id = id, time = time,
    amount = amount, comment = read.note,
  }:select { 'id', 'source', 'native_id', 'time', 'amount', 'comment' }
end

Event:from({ old = OldEvents, current = CurrentEvents }, function(reads)
  local old, current = reads.old, reads.current
  return tq.one_of {
    restore(old, 'old', old.legacy_id, old.recorded_at, old.units / 100),
    restore(current, 'current', current.event_uuid, current.created_at, current.units),
  }
end)

return { project = p, Event = Event, tables = { old = OldEvents, current = CurrentEvents } }
