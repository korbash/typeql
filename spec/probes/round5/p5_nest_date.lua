
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
out.c = G:case{{g.ok, G:case{{g.k:eq(1), tq.tuple(g.ds:to_date(), 1)}, default = tq.tuple(g.ds:to_date(), 2)}}}
return out
