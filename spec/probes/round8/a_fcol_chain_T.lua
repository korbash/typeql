local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V1 = G:filter(g.ok)
local v1 = s.V1:with_namespace(s)
s.V = s.V1:filter(v1.k:ne(3))
local v = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.id = v.id
out.f = v.at:to_timezone(v.zone):to_day()
return out
