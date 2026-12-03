local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.A = G:filter(g.ok)
s.B = G:filter(g.k:eq(1))
s.A.q = g.a
s.B.q = g.k
local out = s.A:with_namespace(O)
out.id = g.id
return out
