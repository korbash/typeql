
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local Cal, cal = W.Cal, W.cal
s.V = G:filter(g.ok)
local vv = s.V:with_namespace(s)
local r = cal.id.key[1]:inverse(vv.at:to_timezone(vv.zone):to_day():lag{order_by = vv.id.key[1]})
local out = s.V:with_namespace(O)
out.identifier = vv.id.key[1]
out.n = r:with_namespace(s).name
out.c = s.V:count{by = r}:at(r)
return out
