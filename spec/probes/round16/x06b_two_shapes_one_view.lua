
local f = tq.use("probe_u16").build({{tag = "d", kind = "deep", table = "T_DEEP"}, {tag = "i", kind = "int", table = "T_INT"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local p = f.probe
return f.show{v = f.fact("p", f.key("pair")).value, w = f.fact("d", f.key("deep")).value, z = f.fact("i", p.n).value}
