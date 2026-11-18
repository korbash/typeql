-- Original fixture retained while its full nullable-copy decoder needs 5.2.
-- Active saved SQL coverage: declarations_api::h_reverse_sources_example_*.
-- Explicit grouped replacement, with every expected row below preserved:
-- declarations_api::h_grouped_copies_preserve_all_original_nullable_reverse_source_rows
-- and spec/reverse_source_model_fixture.lua(copies=true). String/Bool min capability
-- selection is currently absent; no implicit dedup or data repair replaces it.
-- Fictional independent data; each mode gets its own project and binding.
local tq = require('typeql')
local null = require('typeql.json').null
return function(mode, bind)
  local p = tq.project()
  local Source = p:dimension { name = 'EventSource', one_of = {'old', 'current'} }
  local Event = p:dimension {
    name = 'Event', identity = tq.product { source = Source, native_id = tq.String },
    metrics = {
      source = tq.returns(Source), native_id = tq.returns(tq.String),
      time = tq.returns(tq.Time), amount = tq.returns(tq.Number),
      comment = tq.returns(tq.String | nil), enabled = tq.returns(tq.Bool | nil),
    },
  }
  local old = p:table('OldEvents', {
    legacy_id = Event.native_id, recorded_at = Event.time,
    units = Event.amount * 100, note = Event.comment, enabled = Event.enabled,
  })
  local current = p:table('CurrentEvents', {
    event_uuid = Event.native_id, created_at = Event.time,
    units = Event.amount, note = Event.comment, enabled = Event.enabled,
  })
  local function restore(read, source, id, time, amount)
    local origin = id:literal(source, Source)
    return read:assign {
      id = tq.tuple { source = origin, native_id = id }:as_type(Event),
      source = origin, native_id = id, time = time, amount = amount,
      comment = read.note, enabled = read.enabled,
    }:select { 'id', 'source', 'native_id', 'time', 'amount', 'comment', 'enabled' }
  end
  if bind ~= false then
    Event:from({old = old, current = current}, function(reads)
      local a, c = reads.old, reads.current
      if mode == 'filtered' then
        a = a:filter(a.units:gte(100))
        c = c:filter(c.units:lte(5))
      elseif mode == 'archive' then
        a = a:filter(a.legacy_id:is(c.event_uuid):not_())
      end
      return tq.one_of {
        restore(a, 'old', a.legacy_id, a.recorded_at, a.units / 100),
        restore(c, 'current', c.event_uuid, c.created_at, c.units),
      }
    end)
  end
  local day = '2026-01-01T00:00:00Z'
  local old_rows = {
    {legacy_id='same',recorded_at=day,units=200,note='old',enabled=false},
    {legacy_id='old-only',recorded_at=day,units=0,note='',enabled=false},
    {legacy_id='duplicate',recorded_at=day,units=100},
    {legacy_id='duplicate',recorded_at=day,units=100},
  }
  local current_rows = {
    {event_uuid='same',created_at=day,units=3,note='current',enabled=true},
    {event_uuid='new-only',created_at=day,units=10},
    {event_uuid='',created_at=day,units=0,note='',enabled=false},
  }
  -- Each expectation includes the projected identity components as well as metrics.
  local a = {'old','same','old','same',day,2,'old',false}
  local b = {'old','old-only','old','old-only',day,0,'',false}
  local d = {'old','duplicate','old','duplicate',day,1,null,null}
  local c = {'current','same','current','same',day,3,'current',true}
  local n = {'current','new-only','current','new-only',day,10,null,null}
  local e = {'current','','current','',day,0,'',false}
  local expected = mode == 'archive' and {b,d,c,n,e}
    or mode == 'filtered' and {a,d,c,e} or {a,b,d,c,n,e}
  return {
    project=p, Event=Event, Source=Source, restore=restore,
    tables={old=old,current=current}, rows={old=old_rows,current=current_rows},
    queries={events=tq.result('Recovered events', {
      {'identity_source',Event.id.source},{'identity_id',Event.id.native_id},
      {'source',Event.source},{'native_id',Event.native_id},{'time',Event.time},
      {'amount',Event.amount},{'comment',Event.comment},{'enabled',Event.enabled},
    }),count=Event:count()},
    expected={events=expected,count={{#expected}}},
  }
end
