
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
out.a = G:case{{g.ok, G:case{{g.k:gt(1), g.at:to_timezone(g.zone):to_day()}, default = g.ds:to_date()}}}
out.b = G:case{{g.ok, tq.tuple(G:case{{g.k:gt(1), g.big * g.big}}, g.at:to_timezone(g.zone):to_day())}}
out.c = g.ok:choose(g.k:gt(1):choose(g.big * g.big, g.a / g.z), nil)
return out
