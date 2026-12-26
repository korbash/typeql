
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
out.pr = g.id.key[1]:row_number{partition_by = G:case{{g.ok, tq.tuple(g.at:to_timezone(g.zone):to_day(), 0)}}, order_by = g.id.key[1]}
out.lg = G:case{{g.ok, g.at:to_timezone(g.zone):to_day()}}:lag{order_by = g.id.key[1]}
return out
