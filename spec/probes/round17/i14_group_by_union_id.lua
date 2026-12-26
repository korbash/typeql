
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "s", kind = "str", table = "T_STR"}, {tag = "e", kind = "deep3", table = "T_DEEP3"}})
local k = tq.tuple{src = f.target.identifier.source, k = f.target.identifier}
local out = k:image()
out.cnt = f.Target:count{by = k}
out.total = f.target.value:sum{by = k}
return out
