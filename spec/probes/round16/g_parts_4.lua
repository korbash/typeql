
local f = tq.use("probe_u16").build({{tag = "t1", kind = "int", table = "T1"}, {tag = "t2", kind = "int", table = "T2"}, {tag = "t3", kind = "int", table = "T3"}, {tag = "t4", kind = "int", table = "T4"}})
local p = f.probe
return f.show{v = f.fact(p.tag, p.n).value}
