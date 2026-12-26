-- Defect 2: a lookup keyed by the source of rows filtered to one source
-- reads only the part of that source.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local probes = tq.use("early_filter_probes")
local O = tq.file_namespace("output")
local Event, e = probes.tagged(s, dwh)
local next = e.id.key:inverse(tq.tuple{source = e.source, native_id = e.native_id + 1})
e.next_at = next:with_namespace(s).at
O.Rows = Event:filter(e.source:eq("order"):and_(e.at:gte(20)))
local out = O.Rows:with_namespace(O)
out.native_id = e.native_id
out.next_at = e.next_at
return out
