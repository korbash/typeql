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
out.c = G:case{{g.ok, tq.tuple{v = (g.big * g.big), s = g.s, b = g.ok, n = g.x, z = tq.unit}}}
return out
