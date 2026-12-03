local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V1 = G:filter(g.k:lte(2))
local v1 = s.V1:with_namespace(s)
s.V2 = s.V1:filter(v1.a:gt(0))
local v2 = s.V2:with_namespace(s)
s.V3 = s.V2:filter(v2.id:ne(2))
local v3 = s.V3:with_namespace(s)
local out = s.V3:with_namespace(O)
out.id = v3.id
out.a = v3.a
return out
