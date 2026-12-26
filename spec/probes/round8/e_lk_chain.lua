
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
local out = s.V:with_namespace(O)
out.identifier = v.id.key[1]
local r1 = cal.id.key[1]:inverse(v.ds:to_date())
local r2 = cal.id.key[1]:inverse(r1:with_namespace(s).id.key[1])
out.n = r2:with_namespace(s).name
return out
