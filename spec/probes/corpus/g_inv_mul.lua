
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
local key = G:case{{g.ok, g.k * g.k}}
local ref = g.id.key[1]:inverse(key)
out.r = ref:with_namespace(s).k
out.r2 = g.id.key[1]:inverse(g.ok:choose(g.k * g.k, nil)):with_namespace(s).zone
return out
