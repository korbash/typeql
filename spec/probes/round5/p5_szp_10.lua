
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
out.c001 = tq.tuple(g.a / 2, g.x * 1)
out.c002 = tq.tuple(g.a / 2, g.x * 2)
out.c003 = tq.tuple(g.a / 2, g.x * 3)
out.c004 = tq.tuple(g.a / 2, g.x * 4)
out.c005 = tq.tuple(g.a / 2, g.x * 5)
out.c006 = tq.tuple(g.a / 2, g.x * 6)
out.c007 = tq.tuple(g.a / 2, g.x * 7)
out.c008 = tq.tuple(g.a / 2, g.x * 8)
out.c009 = tq.tuple(g.a / 2, g.x * 9)
out.c010 = tq.tuple(g.a / 2, g.x * 10)
return out
