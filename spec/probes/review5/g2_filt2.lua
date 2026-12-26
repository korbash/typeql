
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V = G:filter(g.ok)
local vv = s.V:with_namespace(s)
s.W = s.V:filter(vv.at:to_timezone(vv.zone):to_day():gt(tq.value(tq.Day, "2026-01-01")))
local ww = s.W:with_namespace(s)
local out = s.W:with_namespace(O)
out.identifier = ww.id.key[1]
out.d = ww.at:to_timezone(ww.zone):to_day()
out.t = tq.tuple(ww.at:to_timezone(ww.zone):to_day(), ww.id.key[1])
return out
