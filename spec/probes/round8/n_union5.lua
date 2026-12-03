local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w4")(s, dwh)
local N, n, Mm, mm = W.N, W.n, W.Mm, W.mm
local O = tq.file_namespace("output")
local out = N:with_namespace(O)
out.id = n.id
out.v = N:case{{n.i:eq(1), n.x}, {n.i:eq(2), n.s}, {n.i:eq(3), true}, {n.i:eq(4), tq.unit}, {n.i:eq(0), tq.value(tq.Day, "2026-01-01")}}
return out
