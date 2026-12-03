local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V0 = G:filter(G:case{{g.ok, g.ds:to_date()}}:gt(tq.value(tq.Day, "2025-12-31")))
local v0 = s.V0:with_namespace(s)
s.V1 = s.V0:filter(v0.k:ne(3))
local v1 = s.V1:with_namespace(s)
s.V = s.V1:filter(v1.a:gt(0))
local v = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.id = v.id
out.f = v.ds:to_date()
return out
