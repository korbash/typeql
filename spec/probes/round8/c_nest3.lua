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
out.v = G:case{{g.ok, G:case{{g.k:ne(3), G:case{{g.a:gt(0), g.ds:to_date()}, default = (g.big * 2)}}, default = g.at:to_timezone(g.zone):to_day()}}}
return out
