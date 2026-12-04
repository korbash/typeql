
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
out.a = G:case{{g.ok, g.at:to_timezone(g.zone):to_day()}}:uniq()
out.b = vv.at:to_timezone(vv.zone):to_day():uniq()
out.c = g.ok:choose(g.at:to_timezone(g.zone):to_day(), nil):uniq()
out.d = s.V:count()
return out
