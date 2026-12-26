
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local v = G:case{{g.ok, g.at:to_timezone(g.zone):to_day()}}
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
out.t = tq.tuple(v:top{by = g.x, limit = 1}, g.id.key[1])
return out
