local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V = G:filter(g.ok)
local v = s.V:with_namespace(s)
local I = v.at:to_timezone(v.zone):to_day():image{"d"}
I.n = s.V:count{by = v.at:to_timezone(v.zone):to_day()}
I.m = (v.big * 2):max{by = v.at:to_timezone(v.zone):to_day()}
return I
