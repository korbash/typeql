local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local Cal, cal = W.Cal, W.cal
local O = tq.file_namespace("output")
local n = cal.id:inverse(g.ds:to_date()):with_namespace(s).name
s.V = G:filter(G:case{{g.ok, n:eq("jan1")}, default = false})
local v = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.id = v.id
out.n = s.V:case{{v.id:eq(1), cal.id:inverse(v.ds:to_date()):with_namespace(s).name}, default = "y"}
return out
