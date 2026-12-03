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
out.v = G:case{{g.ok:and_(g.k:eq(1)), g.ds:to_date()}, {g.ok:and_(g.k:eq(2)), (g.big * 2)}, {g.ok:and_(g.k:eq(3)), g.at:to_timezone(g.zone):to_day()}, {g.ok, g.s}, default = g.a}
return out
