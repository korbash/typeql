local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local Cal, cal = W.Cal, W.cal
local Cal, cal = W.Cal, W.cal
s.V = G:filter(g.ok)
local vv = s.V:with_namespace(s)
s.W = s.V:filter(vv.id:lag{order_by = vv.id}:gt(0))
local ww = s.W:with_namespace(s)
local r = cal.id:inverse(ww.at:to_day():lag{order_by = ww.id})
local out = s.W:with_namespace(O)
out.id = ww.id
out.n = r:with_namespace(s).name
return out
