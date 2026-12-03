local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V = G:filter(g.ok)
local vv = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.id = vv.id
out.u = tq.tuple((vv.a / vv.z), 0)
out.g1 = s.V:case{{vv.k:eq(1), tq.tuple((vv.a / vv.z), 1)}}
out.g2 = vv.k:eq(3):choose(tq.tuple(tq.tuple((vv.a / vv.z), 3), (vv.a / vv.z)), nil)
out.sc = (vv.a / vv.z)
return out
