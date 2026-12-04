
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w4").build(s, dwh)
local N, n, Mm, mm = W.N, W.n, W.Mm, W.mm
local O = tq.file_namespace("output")
local key = n.i
local I = key:image{"i"}
I.c = N:count{by = key}
I.sx = n.x:sum{by = key}
return I
