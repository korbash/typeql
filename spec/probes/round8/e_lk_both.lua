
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
out.a = cal.id.key[1]:inverse(G:case{{g.ok, g.ds:to_date()}}):with_namespace(s).name
out.b = cal.id.key[1]:inverse(G:case{{g.ok:and_(g.k:eq(1)), g.ds:to_date()}}):with_namespace(s).name
out.c = cal.id.key[1]:inverse(g.ok:choose(g.at:to_timezone(g.zone):to_day(), nil)):with_namespace(s).name
return out
