-- A window partitioned by the literal source, read for one source and a
-- later time: the source reaches the window input, the time does not.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local probes = tq.use("early_filter_probes")
local O = tq.file_namespace("output")
local Event, e = probes.tagged(s, dwh)
e.rank = e.at:row_number{partition_by = tq.tuple{source = e.source, instance = e.instance}, order_by = e.at}
O.Rows = Event:filter(e.source:eq("order"):and_(e.at:gte(20)))
local out = O.Rows:with_namespace(O)
out.native_id = e.native_id
out.rank = e.rank
return out
