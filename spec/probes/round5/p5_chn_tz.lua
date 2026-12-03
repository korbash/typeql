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
out.c = g.ok:choose(g.k:eq(1):choose(tq.tuple(g.at:to_timezone(g.zone):to_day(), 1), tq.tuple(g.at:to_timezone(g.zone):to_day(), 2)), nil)
return out
