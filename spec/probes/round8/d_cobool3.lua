local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local out = G:with_namespace(O)
out.id = g.id
out.v = g.ok:is(true):and_((g.big * 2):gt(0)):and_(g.ds:to_date():gt(tq.value(tq.Day, "2025-12-31")))
return out
