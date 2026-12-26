
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local Cal, cal = W.Cal, W.cal
local O = tq.file_namespace("output")
local inner = g.id.key[1]:inverse(g.k):with_namespace(s)
local n = cal.id.key[1]:inverse(inner.ds:to_date()):with_namespace(s).name
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
out.c = G:case{{g.k:ne(2), n}, default = "x"}
return out
