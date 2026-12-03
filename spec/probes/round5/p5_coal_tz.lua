local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local f = G:case{{g.ok:is(true), nil}, default = g.at:to_day()}
local out = G:with_namespace(O)
out.id = g.id
out.c = tq.tuple(f:coalesce(g.at:to_timezone(g.zone):to_day()), g.id)
return out
