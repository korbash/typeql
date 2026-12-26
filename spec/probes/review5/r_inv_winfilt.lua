
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local Cal, cal = W.Cal, W.cal
local Cal, cal = W.Cal, W.cal
s.V = G:filter(g.ok)
local vv = s.V:with_namespace(s)
s.W = s.V:filter(vv.id.key[1]:lag{order_by = vv.id.key[1]}:gt(0))
local ww = s.W:with_namespace(s)
local r = cal.id.key[1]:inverse(ww.at:to_day():lag{order_by = ww.id.key[1]})
local out = s.W:with_namespace(O)
out.identifier = ww.id.key[1]
out.n = r:with_namespace(s).name
return out
