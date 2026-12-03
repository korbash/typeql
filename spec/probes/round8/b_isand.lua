local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V = G:filter(g.ok:is(true):and_(g.ds:to_date():gt(tq.value(tq.Day, "2025-12-31"))):and_((g.big * 2):gt(0)))
local v = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.id = v.id
out.f = v.ds:to_date()
return out
