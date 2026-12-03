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
s.V2 = s.V:filter(v.at:lt(tq.value(tq.Time, "2026-01-05T00:00:00Z")))
local v2 = s.V2:with_namespace(s)
s.W = s.V2:filter(v2.ds:to_date():gt(tq.value(tq.Day, "2000-01-01")))
local w = s.W:with_namespace(s)
local out = s.W:with_namespace(O)
out.id = w.id
return out
