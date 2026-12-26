
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "s", kind = "str", table = "T_STR"}, {tag = "e", kind = "deep3", table = "T_DEEP3"}})
local k = f.Target:case{{f.target.value:gt(500), f.target.identifier}, default = tq.unit}
local key = tq.tuple{k = k, z = f.target.identifier.source}
local out = key:image()
out.cnt = f.Target:count{by = key}
return out
