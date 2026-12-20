
local f = tq.use("probe_u16").build({{tag = "d", kind = "deep", table = "T_DEEP"}, {tag = "i", kind = "int", table = "T_INT"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local p = f.probe
local out = f.Target:with_namespace(tq.file_namespace("out"))
out.src = f.target.identifier.source
out.v = f.target.value
return out
