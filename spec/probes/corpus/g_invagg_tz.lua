local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local Cal, cal = W.Cal, W.cal
local key = G:case{{g.ok, g.at:to_timezone(g.zone):to_day()}}
local ref = cal.id:inverse(key)
local out = tq.Unit:with_namespace(O)
out.c = G:count{by = ref}:count()
out.f = ref:count()
out.u = ref:uniq()
return out
