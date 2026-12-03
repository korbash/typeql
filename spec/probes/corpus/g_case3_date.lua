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
out.c001 = G:case{{g.ok, tq.tuple(g.ds:to_date(), 1)}}
out.c002 = G:case{{g.ok, tq.tuple(g.ds:to_date(), 2)}}
out.c003 = G:case{{g.ok, tq.tuple(g.ds:to_date(), 3)}}
return out
