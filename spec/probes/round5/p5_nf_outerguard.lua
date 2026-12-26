
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V1 = G:filter(G:case{{g.ok, g.at:to_timezone(g.zone):to_day():is_not()}, default = false})
local v1 = s.V1:with_namespace(s)
s.V2 = s.V1:filter(v1.ds:to_date():gt(tq.value(tq.Day, "2026-01-01")))
local v2 = s.V2:with_namespace(s)
local out = s.V2:with_namespace(O)
out.identifier = v2.id.key[1]
out.d = v2.ds:to_date()
return out
