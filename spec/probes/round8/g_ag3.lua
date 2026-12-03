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
local key = tq.tuple(v.ds:to_date(), v.k)
local I = key:image{"d", "kk"}
I.n = s.V:count{by = key}
I.m = (v.big * 2):sum{by = key}
return I
