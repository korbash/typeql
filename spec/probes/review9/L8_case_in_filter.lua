
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local Cal, cal = W.Cal, W.cal
local O = tq.file_namespace("output")
local n = cal.id.key[1]:inverse(g.ds:to_date()):with_namespace(s).name
s.V = G:filter(G:case{{g.ok, n:eq("jan1")}, default = false})
local v = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.identifier = v.id.key[1]
out.n = s.V:case{{v.id.key[1]:eq(1), cal.id.key[1]:inverse(v.ds:to_date()):with_namespace(s).name}, default = "y"}
return out
