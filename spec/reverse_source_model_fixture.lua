-- Explicit source selection and decoder formulas. The label gives every factory
-- invocation its own namespace keys; no declaration depends on call order.
local tq=require('typeql')
local group_keys=tq.file_namespace('group_keys')
tq.set_default_namespace(group_keys)
local Identity=tq.product{source=tq.String,native_id=tq.String}
return function(label,mode,copies)
  assert(type(label)=='string' and label~='','decoder factory requires a namespace name')
  local schema=tq.namespace(label)
  local current_role='current_'..label:gsub('[^%w_]','_')
  local old_role='old_'..label:gsub('[^%w_]','_')
  local Event=tq.dimension(tq.String)
  schema.Event=Event
  local event=Event.with_namespace(schema)
  event:declare('id',Identity,{inverse=true})
  event:declare('source',tq.String)
  event:declare('native_id',tq.String)
  event:declare('time',tq.Time)
  event:declare('amount',tq.Number)
  event:declare('comment',tq.String|nil)
  event:declare('enabled',tq.Bool|nil)

  local old_columns=tq.namespace(label..'.old_storage')
  local old=Event.with_namespace(old_columns)
  old.legacy_id=event.native_id;old.recorded_at=event.time
  old.units=event.amount*100;old.note=event.comment;old.enabled=event.enabled
  local current_columns=tq.namespace(label..'.current_storage')
  local current=Event.with_namespace(current_columns)
  current.event_uuid=event.native_id;current.created_at=event.time
  current.units=event.amount;current.note=event.comment;current.enabled=event.enabled
  local Old=old:materialized_as{database='DEFAULT',table='OldEvents'}
  local Current=current:materialized_as{database='DEFAULT',table='CurrentEvents'}
  local old_decoded=tq.namespace(label..'.old_decoded')
  local current_decoded=tq.namespace(label..'.current_decoded')
  local decoded=tq.namespace(label..'.decoded')
  Event.with_namespace(schema):from({old=Old,current=Current},function(reads)
    local a=reads.old.with_namespace(Old.columns)
    local c=reads.current.with_namespace(Current.columns)
    local old_rows,current_rows=reads.old,reads.current
    if mode=='filtered' then
      old_rows=old_rows:filter(a.units:gte(100))
      current_rows=current_rows:filter(c.units:lte(5))
    elseif mode=='archive' then
      -- A metric as a dimension means its input population. Grouping explicitly
      -- makes current native IDs the facts used by this membership check.
      local current_keys=(reads.current:count{by={[current_role]=c.event_uuid}}):defined()
      old_rows=old_rows:filter(a.legacy_id:is(current_keys):not_())
    end
    local old_values={id=a.legacy_id,time=a.recorded_at,amount=a.units/100,comment=a.note,enabled=a.enabled}
    if copies then
      local raw=old_rows.with_namespace(Old.columns)
      local key=raw.legacy_id
      local function optional(value)
        return value:count{by={[old_role]=key}}:gt(0):choose(value:min{by={[old_role]=key}},nil)
      end
      old_rows=(old_rows:count{by={[old_role]=key}}):defined()
      old_values={time=raw.recorded_at:min{by={[old_role]=key}},amount=(raw.units/100):min{by={[old_role]=key}},comment=optional(raw.note),enabled=optional(raw.enabled)}
    end
    local old=old_rows.with_namespace(old_decoded)
    if copies then old_values.id=old_rows.with_namespace(group_keys)[old_role] end
    old.id=tq.tuple{source='old',native_id=old_values.id}
    old.source='old';old.native_id=old_values.id;old.time=old_values.time
    old.amount=old_values.amount;old.comment=old_values.comment;old.enabled=old_values.enabled
    local current=current_rows.with_namespace(current_decoded)
    current.id=tq.tuple{source='current',native_id=c.event_uuid}
    current.source='current';current.native_id=c.event_uuid;current.time=c.created_at
    current.amount=c.units;current.comment=c.note;current.enabled=c.enabled
    local all=tq.one_of{old_rows,current_rows}
    local out=all.with_namespace(decoded)
    -- one_of combines facts. Each common metric is an explicit case, rather
    -- than an implicit same-name dispatch between decoder branches.
    for _,name in ipairs{'id','source','native_id','time','amount','comment','enabled'} do
      out[name]=all:case{{old_rows,old[name]},{current_rows,current[name]}}
    end
    return out
  end,{identity='id'})
  local output=tq.namespace(label..'.output')
  local query=Event.with_namespace(output)
  query.identity_source=event.id.source;query.identity_id=event.id.native_id
  for _,name in ipairs{'source','native_id','time','amount','comment','enabled'} do query[name]=event[name] end
  return Event
end
