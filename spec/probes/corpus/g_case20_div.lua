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
out.c001 = G:case{{g.ok, tq.tuple((g.a / g.z), 1)}}
out.c002 = G:case{{g.ok, tq.tuple((g.a / g.z), 2)}}
out.c003 = G:case{{g.ok, tq.tuple((g.a / g.z), 3)}}
out.c004 = G:case{{g.ok, tq.tuple((g.a / g.z), 4)}}
out.c005 = G:case{{g.ok, tq.tuple((g.a / g.z), 5)}}
out.c006 = G:case{{g.ok, tq.tuple((g.a / g.z), 6)}}
out.c007 = G:case{{g.ok, tq.tuple((g.a / g.z), 7)}}
out.c008 = G:case{{g.ok, tq.tuple((g.a / g.z), 8)}}
out.c009 = G:case{{g.ok, tq.tuple((g.a / g.z), 9)}}
out.c010 = G:case{{g.ok, tq.tuple((g.a / g.z), 10)}}
out.c011 = G:case{{g.ok, tq.tuple((g.a / g.z), 11)}}
out.c012 = G:case{{g.ok, tq.tuple((g.a / g.z), 12)}}
out.c013 = G:case{{g.ok, tq.tuple((g.a / g.z), 13)}}
out.c014 = G:case{{g.ok, tq.tuple((g.a / g.z), 14)}}
out.c015 = G:case{{g.ok, tq.tuple((g.a / g.z), 15)}}
out.c016 = G:case{{g.ok, tq.tuple((g.a / g.z), 16)}}
out.c017 = G:case{{g.ok, tq.tuple((g.a / g.z), 17)}}
out.c018 = G:case{{g.ok, tq.tuple((g.a / g.z), 18)}}
out.c019 = G:case{{g.ok, tq.tuple((g.a / g.z), 19)}}
out.c020 = G:case{{g.ok, tq.tuple((g.a / g.z), 20)}}
return out
