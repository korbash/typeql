
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
out.c1 = G:case{{g.ds:eq("bad"), "bad"}, {g.ds:eq(""), "empty"}, {g.id.key[1]:eq(6), "six"}, default = g.ds:to_date():eq(g.ds:to_date())}
return out
