local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w4")(s, dwh)
local N, n, Mm, mm = W.N, W.n, W.Mm, W.mm
local O = tq.file_namespace("output")
local I = n.x:image{"x"}
I.c = N:count{by = n.x}
I.m = mm.id:inverse(n.x):with_namespace(s).name
return I
