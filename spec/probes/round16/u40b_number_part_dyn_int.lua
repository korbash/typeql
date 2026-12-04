
local f = tq.use("probe_u16").build({{tag = "n", kind = "num", table = "T_NUM"}, {tag = "i", kind = "int", table = "T_INT"}})
local p = f.probe
return f.show{v = f.fact(p.tag, p.n).value}
