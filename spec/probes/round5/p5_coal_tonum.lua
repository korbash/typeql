
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local f = G:case{{g.ok:is(true), nil}, default = g.x}
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
out.c = tq.tuple(f:coalesce(g.s:to_number()), g.id.key[1])
return out
