
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V1 = G:filter(g.ok)
local v1 = s.V1:with_namespace(s)
s.V2 = s.V1:filter(v1.at:to_timezone(v1.zone):to_day():is_not())
local v2 = s.V2:with_namespace(s)
s.V3 = s.V2:filter(v2.ds:to_date():is_not())
local v3 = s.V3:with_namespace(s)
s.V4 = s.V3:filter((v3.big * v3.big):gt(0))
local v4 = s.V4:with_namespace(s)
s.V5 = s.V4:filter((v4.a / v4.z):is_not())
local v5 = s.V5:with_namespace(s)
local out = s.V5:with_namespace(O)
out.identifier = v5.id.key[1]
out.t = tq.tuple(tq.tuple(v5.at:to_timezone(v5.zone):to_day(), v5.ds:to_date()), tq.tuple((v5.big * v5.big), (v5.a / v5.z)))
return out
