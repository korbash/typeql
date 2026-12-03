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
out.v = n.x:to_string():eq("0.1")
out.w = (n.i / 2):to_string():eq("0.5")
return out
