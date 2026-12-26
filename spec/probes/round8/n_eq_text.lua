
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w4").build(s, dwh)
local N, n, Mm, mm = W.N, W.n, W.Mm, W.mm
local O = tq.file_namespace("output")
local out = N:with_namespace(O)
out.identifier = n.id.key[1]
out.v = n.x:to_string():eq("0.1")
out.w = (n.i / 2):to_string():eq("0.5")
return out
