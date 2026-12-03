local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V1 = G:filter(g.ok)
local v1 = s.V1:with_namespace(s)
s.V2 = s.V1:filter(v1.at:to_timezone(v1.zone):to_day():gt(tq.value(tq.Day, "2026-01-01")))
local v2 = s.V2:with_namespace(s)
local key = v2.at:to_timezone(v2.zone):to_day()
local I = key:image{"d"}
I.n = s.V2:count{by = key}
I.m = (v2.big * v2.big):sum{by = key}
I.t = tq.tuple(I.d, I.n)
return I
