
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V = G:filter(g.ok)
local vv = s.V:with_namespace(s)
local key = tq.tuple(vv.at:to_timezone(vv.zone):to_day(), vv.ds:to_date())
local out = s.V:with_namespace(O)
out.identifier = vv.id.key[1]
out.c = s.V:count{by = key}:at(key)
out.k = key
return out
