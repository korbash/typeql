
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
out.p = G:case{{g.ok, tq.tuple(g.at:to_timezone(g.zone):to_day(), 1)}}
out.q = G:case{{g.k:eq(3):and_(g.ok), tq.tuple(g.at:to_timezone(g.zone):to_day(), 2)}}
out.r = G:case{{g.k:eq(1):and_(g.ok:is(true)), g.at:to_timezone(g.zone):to_day()}}
return out
