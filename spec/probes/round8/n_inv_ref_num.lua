local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w4")(s, dwh)
local N, n, Mm, mm = W.N, W.n, W.Mm, W.mm
local O = tq.file_namespace("output")
Mm._value = mm.id * 10
local out = N:with_namespace(O)
out.id = n.id
out.r = mm.id:inverse(n.i / 2)
return out
