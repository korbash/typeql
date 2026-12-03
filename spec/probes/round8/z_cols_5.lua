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
out.c000 = G:case{{g.ok, (g.big * 2)}} + 0
out.c001 = G:case{{g.ok, (g.big * 2)}} + 1
out.c002 = G:case{{g.ok, (g.big * 2)}} + 2
out.c003 = G:case{{g.ok, (g.big * 2)}} + 3
out.c004 = G:case{{g.ok, (g.big * 2)}} + 4
return out
