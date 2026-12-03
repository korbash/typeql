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
out.c004 = G:case{{g.ok, tq.tuple(g.ds:to_date(), 4)}}
out.c005 = G:case{{g.ok, tq.tuple(g.ds:to_date(), 5)}}
out.c006 = G:case{{g.ok, tq.tuple(g.ds:to_date(), 6)}}
out.c007 = G:case{{g.ok, tq.tuple(g.ds:to_date(), 7)}}
out.c008 = G:case{{g.ok, tq.tuple(g.ds:to_date(), 8)}}
out.c009 = G:case{{g.ok, tq.tuple(g.ds:to_date(), 9)}}
out.c010 = G:case{{g.ok, tq.tuple(g.ds:to_date(), 10)}}
out.c011 = G:case{{g.ok, tq.tuple(g.ds:to_date(), 11)}}
out.c012 = G:case{{g.ok, tq.tuple(g.ds:to_date(), 12)}}
out.c013 = G:case{{g.ok, tq.tuple(g.ds:to_date(), 13)}}
out.c014 = G:case{{g.ok, tq.tuple(g.ds:to_date(), 14)}}
out.c015 = G:case{{g.ok, tq.tuple(g.ds:to_date(), 15)}}
out.c016 = G:case{{g.ok, tq.tuple(g.ds:to_date(), 16)}}
out.c017 = G:case{{g.ok, tq.tuple(g.ds:to_date(), 17)}}
out.c018 = G:case{{g.ok, tq.tuple(g.ds:to_date(), 18)}}
out.c019 = G:case{{g.ok, tq.tuple(g.ds:to_date(), 19)}}
out.c020 = G:case{{g.ok, tq.tuple(g.ds:to_date(), 20)}}
return out
