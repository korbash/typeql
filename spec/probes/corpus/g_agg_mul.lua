
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V = G:filter(g.ok)
local vv = s.V:with_namespace(s)
local out = tq.Unit:with_namespace(O)
out.a = G:case{{g.ok, (g.big * g.big)}}:sum()
out.b = (vv.big * vv.big):sum()
out.c = g.ok:choose((g.big * g.big), nil):sum()
out.d = s.V:count()
return out
