-- Defect 2: a filter on the literal source reads only the matching part.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local probes = tq.use("early_filter_probes")
local O = tq.file_namespace("output")
local Event, e = probes.tagged(s, dwh)
O.Rows = Event:filter(e.source:eq("line"):and_(e.at:gte(20)))
local out = O.Rows:with_namespace(O)
out.native_id = e.native_id
out.at = e.at
return out
