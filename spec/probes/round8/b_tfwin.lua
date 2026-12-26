
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V0 = G:filter(g.ok)
local v0 = s.V0:with_namespace(s)
s.V1 = s.V0:filter(v0.ds:to_date():gt(tq.value(tq.Day, "2025-12-30")))
local v1 = s.V1:with_namespace(s)
s.V2 = s.V1:filter(v1.id.key[1]:row_number{order_by = v1.ds:to_date()}:eq(2))
local v2 = s.V2:with_namespace(s)
s.V = s.V2:filter(v2.k:ne(1))
local v = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.identifier = v.id.key[1]
out.f = v.ds:to_date()
return out
