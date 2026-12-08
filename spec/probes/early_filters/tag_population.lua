-- Defect 2: a derived population filtered by the literal source reads
-- only the matching part, also through an aggregate over it.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local probes = tq.use("early_filter_probes")
local O = tq.file_namespace("output")
local Event, e = probes.tagged(s, dwh)
s.Recent = Event:filter(e.at:gte(20))
local recent = s.Recent:with_namespace(s)
recent.per_instance = e.at:count{by = e.instance}:at(recent.instance)
O.Rows = s.Recent:filter(recent.source:eq("order"))
local out = O.Rows:with_namespace(O)
out.native_id = recent.native_id
out.at = recent.at
out.per_instance = recent.per_instance
return out
