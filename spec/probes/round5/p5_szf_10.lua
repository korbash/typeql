
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V = G:filter(g.ok)
local vv = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.identifier = vv.id.key[1]
out.c001 = tq.tuple(vv.ds:to_date(), (vv.a / vv.z) + 1)
out.c002 = tq.tuple(vv.ds:to_date(), (vv.a / vv.z) + 2)
out.c003 = tq.tuple(vv.ds:to_date(), (vv.a / vv.z) + 3)
out.c004 = tq.tuple(vv.ds:to_date(), (vv.a / vv.z) + 4)
out.c005 = tq.tuple(vv.ds:to_date(), (vv.a / vv.z) + 5)
out.c006 = tq.tuple(vv.ds:to_date(), (vv.a / vv.z) + 6)
out.c007 = tq.tuple(vv.ds:to_date(), (vv.a / vv.z) + 7)
out.c008 = tq.tuple(vv.ds:to_date(), (vv.a / vv.z) + 8)
out.c009 = tq.tuple(vv.ds:to_date(), (vv.a / vv.z) + 9)
out.c010 = tq.tuple(vv.ds:to_date(), (vv.a / vv.z) + 10)
return out
