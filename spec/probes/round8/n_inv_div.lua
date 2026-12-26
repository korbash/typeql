
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w4").build(s, dwh)
local N, n, Mm, mm = W.N, W.n, W.Mm, W.mm
local O = tq.file_namespace("output")
local out = N:with_namespace(O)
out.identifier = n.id.key[1]
out.r = mm.id.key[1]:inverse(n.i / 2):with_namespace(s).name
out.q = mm.id.key[1]:inverse(n.x):with_namespace(s).name
return out
