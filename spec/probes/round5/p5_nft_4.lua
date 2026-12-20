
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V1 = G:filter(g.ok)
local v1 = s.V1:with_namespace(s)
s.V2 = s.V1:filter(v1.at:to_timezone(v1.zone):to_day():gt(tq.value(tq.Day, "2000-01-01")))
local v2 = s.V2:with_namespace(s)
s.V3 = s.V2:filter(v2.at:to_timezone(v2.zone):to_day():gt(tq.value(tq.Day, "2000-01-02")))
local v3 = s.V3:with_namespace(s)
s.V4 = s.V3:filter(v3.at:to_timezone(v3.zone):to_day():gt(tq.value(tq.Day, "2000-01-03")))
local v4 = s.V4:with_namespace(s)
local out = s.V4:with_namespace(O)
out.identifier = v4.id.key[1]
out.d = v4.at:to_timezone(v4.zone):to_day()
return out
