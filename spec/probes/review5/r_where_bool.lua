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
local vv = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.id = vv.id
out.b = vv.ds:to_date():eq(vv.ds:to_date())
out.t = tq.tuple(vv.ds:to_date():eq(vv.ds:to_date()), vv.id)
out.m = tq.tuple(vv.s:to_number() * 2, vv.ds:to_date())
return out
