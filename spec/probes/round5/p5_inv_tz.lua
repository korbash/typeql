
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local Cal, cal = W.Cal, W.cal
local r = cal.id.key[1]:inverse(G:case{{g.ok, g.at:to_timezone(g.zone):to_day()}})
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
out.r = tq.tuple(r:with_namespace(s).name, g.id.key[1])
out.n = r:with_namespace(s).name
return out
