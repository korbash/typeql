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
out.c = g.ok:choose(tq.tuple{x = tq.tuple(g.a, g.k), i = 1}, tq.tuple{x = tq.unit, i = 2})
return out
