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
local out = s.V:with_namespace(O)
out.id = vv.id
out.u1 = vv.at:to_timezone(vv.zone):to_day()
out.u2 = tq.tuple(vv.at:to_timezone(vv.zone):to_day(), 2)
out.k1 = s.V:case{{vv.k:eq(2), vv.at:to_timezone(vv.zone):to_day()}}
out.k2 = s.V:case{{vv.k:eq(2), tq.tuple(vv.at:to_timezone(vv.zone):to_day(), 2)}}
out.k3 = vv.k:eq(3):choose(tq.tuple(vv.at:to_timezone(vv.zone):to_day(), 3), nil)
return out
