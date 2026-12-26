
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V = G:filter(g.ok)
local v = s.V:with_namespace(s)
s.V2 = s.V:filter(v.id.key[1]:row_number{order_by = v.id.key[1]}:eq(2))
local v2 = s.V2:with_namespace(s)
s.V3 = s.V2:filter(v2.k:ne(2))
local v3 = s.V3:with_namespace(s)
local out = s.V3:with_namespace(O)
out.identifier = v3.id.key[1]
out.f = v3.ds:to_date()
return out
