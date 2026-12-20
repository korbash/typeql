
local f = tq.use("probe_u16").build({{tag = "d", kind = "deep", table = "T_DEEP"}, {tag = "i", kind = "int", table = "T_INT"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local p = f.probe
local k = f.target.identifier.source
local out = k:image{"src"}
out.cnt = f.Target:count{by = k}
out.sm = f.target.value:sum{by = k}
return out
