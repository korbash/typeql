
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V = G:filter(g.ok)
local v = s.V:with_namespace(s)
s.V2 = s.V:filter(v.ds:to_date():lag{order_by = v.id.key[1]}:gt(tq.value(tq.Day, "2025-12-31")))
local v2 = s.V2:with_namespace(s)
local out = s.V2:with_namespace(O)
out.identifier = v2.id.key[1]
out.f = (v2.big * 2)
return out
