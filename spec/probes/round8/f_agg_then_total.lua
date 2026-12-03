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
s.V2 = s.V:filter(v.k:ne(1))
local v2 = s.V2:with_namespace(s)
local out = s.V2:with_namespace(O)
out.id = v2.id
out.f = v2.ds:to_date()
return out
