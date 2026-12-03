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
local I = g.k:image()
I.a = G:case{{g.ok, (g.big * g.big)}}:sum{by = g.k}
I.b = (vv.big * vv.big):sum{by = vv.k}
I.n = s.V:count{by = vv.k}
return I
