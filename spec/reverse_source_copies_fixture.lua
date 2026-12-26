-- Explicit grouping distinguishes copies of one event from independent events
-- with the same external ID in different sources (spec.sql_suite).
tq.namespace('fixture_copies').build=function(label)
  local schema=tq.namespace(label)
  -- The table keeps copies of one event: its rows are a base of their own
  -- keyed by the load number, and the events collapse the copies by the
  -- event identity.
  schema.EventRow=tq.dimension{key = tq.Integer}
  local row=schema.EventRow:with_namespace(schema)
  row.load_id = row.id.key[1]
  row:declare('native_id',tq.String)
  row:declare('units',tq.Number)
  local dwh=tq.namespace(label..'.dwh')
  local copies=schema.EventRow:materialized_as{database='DEFAULT',table='EventCopies'}
  copies.load_id=row.id.key[1];copies.native_id=row.native_id;copies.units=row.units
  dwh.COPIES=copies
  row:require_storage{from = {dwh.COPIES}}
  local by=row.native_id
  local events=by:image{'identifier'}
  events.amount=(row.units/100):min{by=by}
  schema:with_fields_in(schema).Event=events
  return schema.Event
end
