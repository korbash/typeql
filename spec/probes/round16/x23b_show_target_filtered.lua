
local f = tq.use("probe_u16").build({{tag = "d", kind = "deep", table = "T_DEEP"}, {tag = "i", kind = "int", table = "T_INT"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local p = f.probe
local out = f.Target:filter(f.target.identifier.source:eq("p"))
out.src = f.target.identifier.source
out.v = f.target.value
return out
