local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local Cal, cal = W.Cal, W.cal
s.V = G:filter(g.ok)
local vv = s.V:with_namespace(s)
local r = cal.id:inverse(vv.at:to_timezone(vv.zone):to_day():lag{order_by = vv.id})
local out = s.V:with_namespace(O)
out.id = vv.id
out.n = r:with_namespace(s).name
out.c = s.V:count{by = r}:at(r)
return out
