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
local v = s.V:with_namespace(s)
s.V2 = s.V:filter(cal.id:inverse(v.at:to_timezone(v.zone):to_day()):is_not())
local v2 = s.V2:with_namespace(s)
s.V3 = s.V2:filter(v2.k:ne(3))
local v3 = s.V3:with_namespace(s)
local out = s.V3:with_namespace(O)
out.id = v3.id
out.n = cal.id:inverse(v3.at:to_timezone(v3.zone):to_day()):with_namespace(s).name
return out
