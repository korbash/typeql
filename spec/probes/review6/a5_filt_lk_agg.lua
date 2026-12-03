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
local v = s.V:with_namespace(s)
s.W = s.V:filter(v.ds:to_date():lt(tq.value(tq.Day, "2026-02-01")))
local w = s.W:with_namespace(s)
local r = cal.id:inverse(w.ds:to_date())
local I = w.k:image{"k"}
I.n = w.id:count{by = w.k}
I.names = r:with_namespace(s).name:max{by = w.k}
return I
