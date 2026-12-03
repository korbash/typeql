local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local Cal, cal = W.Cal, W.cal
local O = tq.file_namespace("output")
s.V = G:filter(g.ok)
local v = s.V:with_namespace(s)
local n = cal.id:inverse(v.ds:to_date()):with_namespace(s).name
local out = s.V:with_namespace(O)
out.id = v.id
out.r = v.id:row_number{order_by = n}
out.n = n
return out
