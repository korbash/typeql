
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}, {tag = "k", kind = "int", table = "T_INT3"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local p = f.probe
return f.show{v00 = f.fact("i", p.n + 0).value, v01 = f.fact("j", p.n + 1).value, v02 = f.fact("k", p.n + 2).value, v03 = f.fact("i", p.n + 3).value, v04 = f.fact("j", p.n + 0).value, v05 = f.fact("k", p.n + 1).value, v06 = f.fact("i", p.n + 2).value, v07 = f.fact("j", p.n + 3).value, v08 = f.fact("k", p.n + 0).value, v09 = f.fact("i", p.n + 1).value, v10 = f.fact("j", p.n + 2).value, v11 = f.fact("k", p.n + 3).value, v12 = f.fact("i", p.n + 0).value, v13 = f.fact("j", p.n + 1).value, v14 = f.fact("k", p.n + 2).value, v15 = f.fact("i", p.n + 3).value}
