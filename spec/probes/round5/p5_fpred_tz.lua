local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V = G:filter(G:case{{g.ok, g.at:to_timezone(g.zone):to_day()}}:is_not())
local vv = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.id = vv.id
out.t = tq.tuple(vv.at:to_timezone(vv.zone):to_day(), vv.id)
return out
