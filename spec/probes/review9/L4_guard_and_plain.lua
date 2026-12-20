
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local Cal, cal = W.Cal, W.cal
local O = tq.file_namespace("output")
s.V = G:filter(g.ok)
local v = s.V:with_namespace(s)
local n = cal.id.key[1]:inverse(v.ds:to_date()):with_namespace(s).name
local out = s.V:with_namespace(O)
out.identifier = v.id.key[1]
out.a = s.V:case{{v.id.key[1]:eq(1), n}, default = "x"}
out.b = n
return out
