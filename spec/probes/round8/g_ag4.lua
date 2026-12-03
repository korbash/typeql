local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local key = G:case{{g.ok, (g.big * 2)}}
local I = key:image{"m"}
I.n = G:count{by = key}
return I
