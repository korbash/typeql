
local f = tq.use("probe_u16").build({{tag = "p", kind = "pair", table = "T_PAIR"}, {tag = "q", kind = "pairi", table = "T_PAIRI"}})
local p = f.probe
local k = f.key("pair")
local out = k:image{"a", "b"}
out.cnt = f.Probe:count{by = k}
return out
