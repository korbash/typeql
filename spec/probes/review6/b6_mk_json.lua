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
local c = G:case{{g.z:eq(0), "zero"}, {g.k:eq(1), g.ds:to_date()}, {g.k:eq(3), g.big * 2}}
out.t = tq.tuple(c, g.id)
return out
