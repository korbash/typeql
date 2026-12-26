tq.use("u16", {only = {"identifier"}})

local f = tq.use("probe_u16").build({{tag = "t1", kind = "int", table = "T1"}, {tag = "t2", kind = "int", table = "T2"}, {tag = "t3", kind = "int", table = "T3"}, {tag = "t4", kind = "int", table = "T4"}, {tag = "t5", kind = "int", table = "T5"}, {tag = "t6", kind = "int", table = "T6"}, {tag = "t7", kind = "int", table = "T7"}, {tag = "t8", kind = "int", table = "T8"}, })
local p = f.probe
return f.show{t = f.fact(p.tag, p.n), u = f.fact(p.tag, p.n), w = f.fact(p.tag, p.n).value}
