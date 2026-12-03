local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V = G:filter(G:count{by = g.ok}:at(g.ok):eq(3))
local v = s.V:with_namespace(s)
s.V2 = s.V:filter(v.ds:to_date():gt(tq.value(tq.Day, "2025-12-31")))
local v2 = s.V2:with_namespace(s)
s.V3 = s.V2:filter(v2.k:ne(3))
local v3 = s.V3:with_namespace(s)
local out = s.V3:with_namespace(O)
out.id = v3.id
out.f = (v3.big * 2)
return out
