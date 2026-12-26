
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
out.c = G:case{{g.id.key[1]:eq(1), n}, {g.id.key[1]:eq(5), n:upper()}, {g.id.key[1]:eq(3), n:lower()}, default = "x"}
return out
