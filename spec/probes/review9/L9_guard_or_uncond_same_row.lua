
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local Cal, cal = W.Cal, W.cal
local O = tq.file_namespace("output")
local n = cal.id.key[1]:inverse(g.ds:to_date()):with_namespace(s).name
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
out.a = G:case{{g.ok, n}, default = "x"}
out.b = G:case{{g.id.key[1]:eq(1), n}, {g.id.key[1]:eq(3), n}, default = "z"}
out.c = G:case{{g.ok, G:case{{g.k:eq(1), n:upper()}, default = n:lower()}}, default = "w"}
return out
