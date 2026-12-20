
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w4").build(s, dwh)
local N, n, Mm, mm = W.N, W.n, W.Mm, W.mm
local O = tq.file_namespace("output")
local out = N:with_namespace(O)
out.identifier = n.id.key[1]
out.v = N:case{{n.i:gt(2), tq.tuple(n.i / 2, n.x)}, {n.s:is_not(), n.s}}
return out
