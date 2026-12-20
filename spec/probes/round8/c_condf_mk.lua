
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
out.v = G:case{{g.ok:is(true):not_(), "no"}, {g.ds:to_date():gt(tq.value(tq.Day, "2026-01-01")), (g.big * 2)}, default = g.ds:to_date()}
return out
