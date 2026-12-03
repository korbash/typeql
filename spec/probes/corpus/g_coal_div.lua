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
local f = G:case{{g.ok:is(true), nil}, default = 0}
out.c1 = f:coalesce((g.a / g.z))
out.c2 = tq.tuple(f:coalesce((g.a / g.z)), 2)
out.c3 = f:coalesce((g.a / g.z), (g.a / g.z))
return out
