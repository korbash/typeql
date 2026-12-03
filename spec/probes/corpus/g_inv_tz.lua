local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local Cal, cal = W.Cal, W.cal
local out = G:with_namespace(O)
out.id = g.id
local key = G:case{{g.ok, g.at:to_timezone(g.zone):to_day()}}
local ref = cal.id:inverse(key)
out.n = ref:with_namespace(s).name
out.n2 = cal.id:inverse(key):with_namespace(s).name
return out
