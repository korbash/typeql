-- Synthetic models for early filters (docs/sql-generation.md §6).
local probes = tq.namespace("early_filter_probes")

local function literal(value) return tq.value(tq.String, value) end

-- Events stored in two parts split by the literal source of their identity.
function probes.tagged(ns, dwh)
  ns.Event = tq.dimension()
  local Event = ns.Event
  local e = Event:with_namespace(ns)
  e:declare("id", tq.product{source = literal("line") | literal("order"), native_id = tq.Integer}, {inverse = true})
  e:declare("at", tq.Integer)
  e:declare("instance", tq.Integer)
  local function part(source, name)
    local t = Event:filter(e.id.source:eq(source)):materialized_as{database = "fixture", table = name, key = {"NATIVE_ID"}}
    t.NATIVE_ID = e.id.native_id
    t.AT = e.at
    t.INSTANCE = e.instance
    return t
  end
  dwh.LINES = part("line", "EF_LINES")
  dwh.ORDERS = part("order", "EF_ORDERS")
  e:require_storage{from = {dwh.LINES, dwh.ORDERS}}
  e.source = e.id.source
  e.native_id = e.id.native_id
  return Event, e
end
