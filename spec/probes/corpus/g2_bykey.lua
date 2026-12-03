local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V = G:filter(g.ok)
local vv = s.V:with_namespace(s)
local key = vv.at:to_timezone(vv.zone):to_day()
local I = key:image()
I.n = s.V:count{by = key}
I.m = (vv.big * vv.big):sum{by = key}
return I
