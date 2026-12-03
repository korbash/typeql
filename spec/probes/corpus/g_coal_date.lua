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
local f = G:case{{g.ok:is(true), nil}, default = g.at:to_day()}
out.c1 = f:coalesce(g.ds:to_date())
out.c2 = tq.tuple(f:coalesce(g.ds:to_date()), 2)
out.c3 = f:coalesce(g.ds:to_date(), g.ds:to_date())
return out
