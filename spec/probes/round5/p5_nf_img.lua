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
local I = v2.k:image{"kk"}
I.n = s.V2:count{by = v2.k}
I.d = v2.at:to_timezone(v2.zone):to_day():max{by = v2.k}
s.IMG = I
local im = s.IMG:with_namespace(s)
s.IF = s.IMG:filter(im.d:gt(tq.value(tq.Day, "2026-01-02")))
return s.IF
