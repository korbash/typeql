local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local key = tq.tuple(G:case{{g.ok, g.ds:to_date()}}, g.k)
local I = key:image{"d", "kk"}
I.n = G:count{by = key}
return I
