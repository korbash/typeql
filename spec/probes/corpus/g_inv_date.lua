
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local Cal, cal = W.Cal, W.cal
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
local key = G:case{{g.ok, g.ds:to_date()}}
out.n = cal.id.key[1]:inverse(key):with_namespace(s).name
out.t = tq.tuple(cal.id.key[1]:inverse(key):with_namespace(s).name, g.id.key[1])
return out
