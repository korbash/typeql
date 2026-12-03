local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V = G:filter(g.at:gte(tq.value(tq.Time, "2026-01-04T00:00:00Z")))
local v = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.id = v.id
out.d = v.ds
return out
