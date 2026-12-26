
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
out.u = tq.tuple(vv.s:to_number(), 0)
out.g1 = s.V:case{{vv.k:eq(1), tq.tuple(vv.s:to_number(), 1)}}
out.g2 = vv.k:eq(3):choose(tq.tuple(tq.tuple(vv.s:to_number(), 3), vv.s:to_number()), nil)
out.sc = vv.s:to_number()
return out
