local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local key = G:case{{g.ok, tq.tuple(g.at:to_timezone(g.zone):to_day(), g.k)}}
local I = key:image{"v", "kk"}
I.n = G:count{by = key}
I.sa = g.a:sum{by = key}
return I
