
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local x = G:case{{g.ok, g.at:to_day()}, {g.ok:is(false), g.a}}
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
out.j = tq.tuple(x, g.id.key[1])
out.o = tq.tuple{v = x, w = tq.tuple(x, true)}
return out
