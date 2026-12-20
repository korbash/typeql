
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w4").build(s, dwh)
local N, n, Mm, mm = W.N, W.n, W.Mm, W.mm
local O = tq.file_namespace("output")
Mm._value = mm.id.key[1] * 10
local out = N:with_namespace(O)
out.identifier = n.id.key[1]
out.r = mm.id.key[1]:inverse(n.i / 2)
return out
