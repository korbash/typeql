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
out.v = G:case{{g.ok:is(true):not_(), 0}, {(g.big * 2):gt(100), 1}, {g.ds:to_date():gt(tq.value(tq.Day, "2026-01-01")), 2}, default = 3}
return out
