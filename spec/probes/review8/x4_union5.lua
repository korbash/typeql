local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local x = G:case{{g.k:eq(1), g.at:to_day()}, {g.k:eq(2), g.a}, {g.k:eq(3), g.zone}, {g.id:eq(6), g.ok}, {g.id:eq(5), g.at}}
local out = G:with_namespace(O)
out.id = g.id
out.j = tq.tuple(x, g.id)
return out
