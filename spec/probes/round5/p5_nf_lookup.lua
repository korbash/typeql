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
local Cal, cal = W.Cal, W.cal
local r = cal.id:inverse(v2.at:to_timezone(v2.zone):to_day())
local out = s.V2:with_namespace(O)
out.id = v2.id
out.n = r:with_namespace(s).name
out.t = tq.tuple(v2.at:to_timezone(v2.zone):to_day(), r:with_namespace(s).name)
return out
