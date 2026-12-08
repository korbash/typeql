-- An image over both parts whose filter fixes the literal source role reads
-- only the part of that source.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local probes = tq.use("early_filter_probes")
local O = tq.file_namespace("output")
local Event, e = probes.tagged(s, dwh)
local key = tq.tuple{source = e.source, instance = e.instance}
local groups = key:image()
groups.events = Event:count{by = key}
groups.last = e.at:max{by = key}
s.Groups = groups
local g = s.Groups:with_namespace(s)
O.Rows = s.Groups:filter(g.source:eq("order"))
local out = O.Rows:with_namespace(O)
out.instance = g.instance
out.events = g.events
out.last = g.last
return out
