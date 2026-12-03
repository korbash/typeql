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
out.u = tq.tuple(vv.at:to_timezone(vv.zone):to_day(), 0)
out.g1 = s.V:case{{vv.k:eq(1), tq.tuple(vv.at:to_timezone(vv.zone):to_day(), 1)}}
out.g2 = vv.k:eq(3):choose(tq.tuple(tq.tuple(vv.at:to_timezone(vv.zone):to_day(), 3), vv.at:to_timezone(vv.zone):to_day()), nil)
out.sc = vv.at:to_timezone(vv.zone):to_day()
return out
