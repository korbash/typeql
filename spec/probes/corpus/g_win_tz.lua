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
out.rn = vv.id:row_number{order_by = vv.at:to_timezone(vv.zone):to_day()}
out.lg = vv.at:to_timezone(vv.zone):to_day():lag{order_by = vv.id}
out.pr = vv.id:row_number{partition_by = s.V:case{{vv.k:lt(3), vv.at:to_timezone(vv.zone):to_day()}}, order_by = vv.id}
return out
