local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local out = G:with_namespace(O)
out.id = g.id
out.c1 = G:case{{g.id:is(1, 3), tq.tuple((g.a / g.z), 1)}, {g.id:eq(5), tq.tuple((g.a / g.z), 5)}}
out.c2 = g.ok:choose(tq.tuple((g.a / g.z), 2), nil)
out.c3 = G:case{{g.id:is(1, 5), (g.a / g.z)}}
return out
