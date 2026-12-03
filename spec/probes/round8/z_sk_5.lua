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
out.v = G:case{{g.ok:and_(g.big:lt(300000)), (g.big * 2) + 0}, {g.ok:and_(g.big:lt(600000)), (g.big * 2) + 1}, {g.ok:and_(g.big:lt(900000)), (g.big * 2) + 2}, {g.ok:and_(g.big:lt(1200000)), (g.big * 2) + 3}, {g.ok:and_(g.big:lt(1500000)), (g.big * 2) + 4}, default = g.k}
return out
