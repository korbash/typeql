
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local Cal, cal = W.Cal, W.cal
s.V = G:filter(g.ok)
local v = s.V:with_namespace(s)
s.V2 = s.V:filter(cal.id.key[1]:inverse(v.at:to_timezone(v.zone):to_day()):is_not())
local v2 = s.V2:with_namespace(s)
s.V3 = s.V2:filter(v2.k:ne(3))
local v3 = s.V3:with_namespace(s)
local out = s.V3:with_namespace(O)
out.identifier = v3.id.key[1]
out.n = cal.id.key[1]:inverse(v3.at:to_timezone(v3.zone):to_day()):with_namespace(s).name
return out
