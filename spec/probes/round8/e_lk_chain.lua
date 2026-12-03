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
local out = s.V:with_namespace(O)
out.id = v.id
local r1 = cal.id:inverse(v.ds:to_date())
local r2 = cal.id:inverse(r1:with_namespace(s).id)
out.n = r2:with_namespace(s).name
return out
