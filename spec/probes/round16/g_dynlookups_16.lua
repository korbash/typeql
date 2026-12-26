
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}, {tag = "k", kind = "int", table = "T_INT3"}})
local p = f.probe
return f.show{v00 = f.fact(p.tag, p.n + 0).value, v01 = f.fact(p.tag, p.n + 1).value, v02 = f.fact(p.tag, p.n + 2).value, v03 = f.fact(p.tag, p.n + 3).value, v04 = f.fact(p.tag, p.n + 4).value, v05 = f.fact(p.tag, p.n + 5).value, v06 = f.fact(p.tag, p.n + 6).value, v07 = f.fact(p.tag, p.n + 7).value, v08 = f.fact(p.tag, p.n + 8).value, v09 = f.fact(p.tag, p.n + 9).value, v10 = f.fact(p.tag, p.n + 10).value, v11 = f.fact(p.tag, p.n + 11).value, v12 = f.fact(p.tag, p.n + 12).value, v13 = f.fact(p.tag, p.n + 13).value, v14 = f.fact(p.tag, p.n + 14).value, v15 = f.fact(p.tag, p.n + 15).value}
