
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V = G:filter(g.ok)
local out = s.V:with_namespace(O)
out.identifier = g.id.key[1]
out.a1 = g.ds:to_date()
out.a2 = tq.tuple(g.ds:to_date(), 2)
out.a3 = tq.tuple{x = g.ds:to_date(), y = g.id.key[1]}
return out
