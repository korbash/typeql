
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local Cal, cal = W.Cal, W.cal
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
local key = G:case{{g.ok, g.at:to_timezone(g.zone):to_day()}}
local ref = cal.id.key[1]:inverse(key)
out.n = ref:with_namespace(s).name
out.n2 = cal.id.key[1]:inverse(key):with_namespace(s).name
return out
