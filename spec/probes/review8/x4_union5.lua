
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local x = G:case{{g.k:eq(1), g.at:to_day()}, {g.k:eq(2), g.a}, {g.k:eq(3), g.zone}, {g.id.key[1]:eq(6), g.ok}, {g.id.key[1]:eq(5), g.at}}
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
out.j = tq.tuple(x, g.id.key[1])
return out
