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
s.W = s.V:filter(v.ds:to_date():gt(tq.value(tq.Day, "2026-01-01")))
local w = s.W:with_namespace(s)
local out = s.W:with_namespace(O)
out.id = w.id
out.d = w.ds:to_date()
out.q = w.ds:to_date():gt(tq.value(tq.Day, "2026-01-01"))
return out
