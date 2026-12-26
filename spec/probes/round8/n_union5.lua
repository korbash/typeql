
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w4").build(s, dwh)
local N, n, Mm, mm = W.N, W.n, W.Mm, W.mm
local O = tq.file_namespace("output")
local out = N:with_namespace(O)
out.identifier = n.id.key[1]
out.v = N:case{{n.i:eq(1), n.x}, {n.i:eq(2), n.s}, {n.i:eq(3), true}, {n.i:eq(4), tq.unit}, {n.i:eq(0), tq.value(tq.Day, "2026-01-01")}}
return out
