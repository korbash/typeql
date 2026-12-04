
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
out.a = G:case{{g.ok, g.ds:to_date()}}:max()
out.b = vv.ds:to_date():max()
out.c = g.ok:choose(g.ds:to_date(), nil):max()
out.d = s.V:count()
return out
