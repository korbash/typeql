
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
s.V2 = s.V:filter(cal.id.key[1]:inverse(v.ds:to_date()):is_not())
local v2 = s.V2:with_namespace(s)
local out = s.V2:with_namespace(O)
out.identifier = v2.id.key[1]
out.n = cal.id.key[1]:inverse(v2.ds:to_date()):with_namespace(s).name
return out
