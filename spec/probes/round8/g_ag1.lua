
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V = G:filter(g.ok)
local v = s.V:with_namespace(s)
local I = v.k:image{"k"}
I.mx = v.ds:to_date():max{by = v.k}
I.n = v.id.key[1]:count{by = v.k}
return I
