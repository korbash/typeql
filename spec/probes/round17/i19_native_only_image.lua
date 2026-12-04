
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local k = tq.tuple{n = f.target.id.native, s = f.target.id.source}
local out = k:image()
out.cnt = f.Target:count{by = k}
return out
