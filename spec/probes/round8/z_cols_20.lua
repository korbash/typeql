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
out.c005 = G:case{{g.ok, (g.big * 2)}} + 5
out.c006 = G:case{{g.ok, (g.big * 2)}} + 6
out.c007 = G:case{{g.ok, (g.big * 2)}} + 7
out.c008 = G:case{{g.ok, (g.big * 2)}} + 8
out.c009 = G:case{{g.ok, (g.big * 2)}} + 9
out.c010 = G:case{{g.ok, (g.big * 2)}} + 10
out.c011 = G:case{{g.ok, (g.big * 2)}} + 11
out.c012 = G:case{{g.ok, (g.big * 2)}} + 12
out.c013 = G:case{{g.ok, (g.big * 2)}} + 13
out.c014 = G:case{{g.ok, (g.big * 2)}} + 14
out.c015 = G:case{{g.ok, (g.big * 2)}} + 15
out.c016 = G:case{{g.ok, (g.big * 2)}} + 16
out.c017 = G:case{{g.ok, (g.big * 2)}} + 17
out.c018 = G:case{{g.ok, (g.big * 2)}} + 18
out.c019 = G:case{{g.ok, (g.big * 2)}} + 19
return out
