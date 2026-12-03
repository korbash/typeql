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
local I = g.k:image()
I.a = G:case{{g.ok, g.at:to_timezone(g.zone):to_day()}}:uniq{by = g.k}
I.b = vv.at:to_timezone(vv.zone):to_day():uniq{by = vv.k}
I.n = s.V:count{by = vv.k}
return I
