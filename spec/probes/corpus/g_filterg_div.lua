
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
out.a1 = (g.a / g.z)
out.a2 = tq.tuple((g.a / g.z), 2)
out.a3 = tq.tuple{x = (g.a / g.z), y = g.id.key[1]}
return out
