local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V = G:filter(g.ok)
local v = s.V:with_namespace(s)
s.V2 = s.V:filter(v.ds:to_date():gt(tq.value(tq.Day, "2025-12-31")))
local v2 = s.V2:with_namespace(s)
local out = s.V2:with_namespace(O)
out.id = v2.id
out.c = s.V2:count{by = v2.ok}:at(v2.ok)
return out
