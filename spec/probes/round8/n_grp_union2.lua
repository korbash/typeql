local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w4")(s, dwh)
local N, n, Mm, mm = W.N, W.n, W.Mm, W.mm
local O = tq.file_namespace("output")
local key = N:case{{n.i:eq(1), n.i}, {n.i:eq(3), n.s}, {n.i:eq(2), n.s:to_number():coalesce(1)}}
local I = key:image{"k"}
I.c = N:count{by = key}
return I
