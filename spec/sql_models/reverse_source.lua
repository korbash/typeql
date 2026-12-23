-- Events stored in an old and a current table (docs/reverse-sources.md). The
-- label gives every factory invocation its own namespace keys; no declaration
-- depends on call order.
--
-- Plain and filtered without copies: Event is a base recovered from two parts
-- split by the literal of its identity source; OLD stores amount * 100 (rule 5)
-- and the filtered mode states the row condition of foreign rows with a table
-- inverse. With copies the old table keeps several rows of one event: its rows
-- are a base of their own keyed by the load number (a row key distinguishes
-- rows, not facts, semantics §5.4), and the old events collapse the copies by
-- the event identity in ordinary formulas. The archive mode keeps old events
-- absent from the current table; a table inverse cannot read another table
-- (logs/T3c/bugs.md T3c-7), so it is a formula over the stored rows too.

local function literal(value) return tq.value(tq.String,value) end
local Identity=tq.product{source=literal('old')|literal('current'),native_id=tq.String}
local fields={'source','native_id','time','amount','comment','enabled'}

local function parts(label,mode)
  local schema=tq.namespace(label)
  schema.Event=tq.dimension{key = Identity}
  local Event=schema.Event
  local event=Event:with_namespace(schema)

  event:declare('time',tq.Time)
  event:declare('amount',tq.Number)
  event:declare('comment',tq.String|nil)
  event:declare('enabled',tq.Bool|nil)
  event.identifier=event.id.key
  event.source=event.id.key.source
  event.native_id=event.id.key.native_id

  local dwh=tq.namespace(label..'.dwh')
  local function part(source,table_name,key)
    return Event:filter(event.id.key.source:eq(source)):materialized_as{database='DEFAULT',table=table_name,key={key}}
  end
  local old=part('old','OldEvents','legacy_id')
  old.legacy_id=event.id.key.native_id
  old.recorded_at=event.time
  old.units=event.amount*100
  old.note=event.comment
  old.enabled=event.enabled
  local current=part('current','CurrentEvents','event_uuid')
  current.event_uuid=event.id.key.native_id
  current.created_at=event.time
  current.units=event.amount
  current.note=event.comment
  current.enabled=event.enabled
  if mode=='filtered' then
    old:with_inverse(function(rows) return rows:filter(rows.units:gte(100)) end)
    current:with_inverse(function(rows) return rows:filter(rows.units:lte(5)) end)
  end
  dwh.OLD=old
  dwh.CURRENT=current
  event:require_storage{from = {dwh.OLD,dwh.CURRENT}}
  return Event,event
end

local function rows(label,mode,with_copies)
  local schema=tq.namespace(label)
  local dwh=tq.namespace(label..'.dwh')
  schema.OldRow=tq.dimension{key = with_copies and tq.Integer or tq.String}
  local row=schema.OldRow:with_namespace(schema)
  local columns={'legacy_id','recorded_at','units','note','enabled'}
  if with_copies then
    row.load_id = row.id.key[1]
    row:declare('legacy_id',tq.String)
    table.insert(columns,1,'load_id')
  else
    row.legacy_id = row.id.key[1]
  end
  row:declare('recorded_at',tq.Time)
  row:declare('units',tq.Number);row:declare('note',tq.String|nil);row:declare('enabled',tq.Bool|nil)
  schema.CurrentRow=tq.dimension{key = tq.String}
  local current_row=schema.CurrentRow:with_namespace(schema)
  current_row.event_uuid = current_row.id.key[1];current_row:declare('created_at',tq.Time)
  current_row:declare('units',tq.Number);current_row:declare('note',tq.String|nil)
  current_row:declare('enabled',tq.Bool|nil)
  local old=schema.OldRow:materialized_as{database='DEFAULT',table='OldEvents'}
  for _,name in ipairs(columns) do
    if name == columns[1] then old[name] = row.id.key[1]
    else old[name] = row[name] end
  end
  dwh.OLD=old
  local current=schema.CurrentRow:materialized_as{database='DEFAULT',table='CurrentEvents'}
  current.event_uuid = current_row.id.key[1]
  for _,name in ipairs{'created_at','units','note','enabled'} do current[name]=current_row[name] end
  dwh.CURRENT=current
  row:require_storage{from = {dwh.OLD}}
  current_row:require_storage{from = {dwh.CURRENT}}

  local old_rows,current_rows=schema.OldRow,schema.CurrentRow
  if mode=='filtered' then
    old_rows=old_rows:filter(row.units:gte(100))
    current_rows=current_rows:filter(current_row.units:lte(5))
  elseif mode=='archive' then
    old_rows=old_rows:filter(row.legacy_id:is(current_row.event_uuid:image()):not_())
  end
  local raw=old_rows:with_namespace(schema)
  local key=raw.legacy_id
  local function optional(value)
    return value:count{by=key}:gt(0):choose(value:min{by=key},nil)
  end
  -- Bool is unordered (semantics §3.4); the copy is true when all of its
  -- non-null values are true, as min over false < true was.
  local function optional_flag(value)
    return raw:case{{value:is(true),1},{value:is(false),0}}:min{by=key}:eq(1)
  end
  local old_decoded=tq.namespace(label..'.old_decoded')
  old_decoded:with_fields_in(old_decoded).OldRows=key:image{'grouped_native_id'}
  local OldEvents=old_decoded.OldRows
  local old_event=OldEvents:with_namespace(old_decoded)
  local native_id=old_event.grouped_native_id
  old_event.identifier=tq.tuple{source='old',native_id=native_id}
  old_event.source='old';old_event.native_id=native_id
  old_event.time=raw.recorded_at:min{by=key}
  old_event.amount=(raw.units/100):min{by=key}
  old_event.comment=optional(raw.note)
  old_event.enabled=optional_flag(raw.enabled)
  local current_event={
    identifier=tq.tuple{source='current',native_id=current_row.event_uuid},
    source='current',native_id=current_row.event_uuid,time=current_row.created_at,
    amount=current_row.units,comment=current_row.note,enabled=current_row.enabled,
  }
  local all=tq.one_of{OldEvents,current_rows}
  -- The branches share no field names: the current rows are described by
  -- plain expressions. Each field of the union is therefore an explicit case.
  for _,name in ipairs{'identifier',table.unpack(fields)} do
    all[name]=all:case{{all:is(OldEvents),old_event[name]},{all:is(current_rows),current_event[name]}}
  end
  local decoded=tq.namespace(label..'.decoded')
  schema:with_fields_in(decoded).Event=all
  return schema.Event,schema.Event:with_namespace(decoded)
end

tq.namespace('fixture_reverse_source').build = function(label,mode,with_copies)
  assert(type(label)=='string' and label~='','event factory requires a namespace name')
  local Event,event
  if with_copies or mode=='archive' then
    Event,event=rows(label,mode,with_copies)
  else
    Event,event=parts(label,mode)
  end
  local query=Event:with_namespace(tq.namespace(label..'.output'))
  query.identity_source=event.identifier.source;query.identity_id=event.identifier.native_id
  for _,name in ipairs(fields) do query[name]=event[name] end
  return Event
end
