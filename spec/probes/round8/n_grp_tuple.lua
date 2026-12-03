local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w4")(s, dwh)
local N, n, Mm, mm = W.N, W.n, W.Mm, W.mm
local O = tq.file_namespace("output")
local key = tq.tuple(n.i / 2, n.s:to_number())
local I = key:image{"v", "w"}
I.c = N:count{by = key}
return I
