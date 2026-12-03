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
out.c = G:case{{g.ds:eq("bad"), g.x}, {g.id:eq(3), g.s:to_number()}, {g.ds:eq(""), "empty"}, {g.id:eq(6), false}, default = g.ds:to_date():eq(g.ds:to_date())}
return out
