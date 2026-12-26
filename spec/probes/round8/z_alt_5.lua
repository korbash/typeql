
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V0 = G:filter(g.ok)
local v0 = s.V0:with_namespace(s)
s.V1 = s.V0:filter(v0.k:ne(101))
local v1 = s.V1:with_namespace(s)
s.V2 = s.V1:filter(v1.ds:to_date():gt(tq.value(tq.Day, "1990-01-03")))
local v2 = s.V2:with_namespace(s)
s.V3 = s.V2:filter(v2.k:ne(103))
local v3 = s.V3:with_namespace(s)
s.V4 = s.V3:filter(v3.ds:to_date():gt(tq.value(tq.Day, "1990-01-05")))
local v4 = s.V4:with_namespace(s)
s.V = s.V4:filter(v4.k:ne(105))
local v = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.identifier = v.id.key[1]
out.f = v.ds:to_date()
return out
