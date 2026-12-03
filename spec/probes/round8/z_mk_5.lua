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
out.v = G:case{{g.ok:and_(g.big:lt(300000)), g.ds:to_date()}, {g.ok:and_(g.big:lt(600000)), (g.big * 2)}, {g.ok:and_(g.big:lt(900000)), g.s}, {g.ok:and_(g.big:lt(1200000)), g.at:to_timezone(g.zone):to_day()}, {g.ok:and_(g.big:lt(1500000)), tq.tuple(g.ds:to_date(), (g.big * 2))}, default = g.k}
return out
