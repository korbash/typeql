
local f = tq.use("probe_u16").build({{tag = "d", kind = "deep", table = "T_DEEP"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local p = f.probe
return f.show{v = f.fact(p.tag, f.key("deep")).value}
