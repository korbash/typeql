
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
out.c1 = tq.tuple(G:case{{g.z:eq(0), "zero"}, {g.k:eq(1), g.ds:to_date():eq(g.ds:to_date())}}, 1)
return out
