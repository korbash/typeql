
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V = G:filter(G:case{{g.ok, (g.big * g.big)}}:is_not())
local vv = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.identifier = vv.id.key[1]
out.t = tq.tuple((vv.big * vv.big), vv.id.key[1])
return out
