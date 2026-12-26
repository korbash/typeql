
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
out.j = tq.tuple{a = g.ok:choose(g.at:to_timezone(g.zone):to_day(), nil), b = tq.tuple(G:case{{g.ok, g.at:to_timezone(g.zone):to_day()}}, g.id.key[1]), c = g.ok}
return out
