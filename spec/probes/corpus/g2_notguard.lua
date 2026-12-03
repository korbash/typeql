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
out.a = G:case{{g.ok:is_not(true), nil}, default = g.at:to_timezone(g.zone):to_day()}
out.b = G:case{{g.ok:is(false, nil), nil}, {g.k:gt(0), tq.tuple(g.big * g.big, g.at:to_timezone(g.zone):to_day())}}
return out
