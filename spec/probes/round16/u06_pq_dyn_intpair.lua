
local f = tq.use("probe_u16").build({{tag = "p", kind = "pair", table = "T_PAIR"}, {tag = "q", kind = "pairi", table = "T_PAIRI"}})
local p = f.probe
return f.show{v = f.fact(p.tag, f.key("pairi")).value}
