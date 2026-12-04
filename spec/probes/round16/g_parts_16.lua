
local f = tq.use("probe_u16").build({{tag = "t1", kind = "int", table = "T1"}, {tag = "t2", kind = "int", table = "T2"}, {tag = "t3", kind = "int", table = "T3"}, {tag = "t4", kind = "int", table = "T4"}, {tag = "t5", kind = "int", table = "T5"}, {tag = "t6", kind = "int", table = "T6"}, {tag = "t7", kind = "int", table = "T7"}, {tag = "t8", kind = "int", table = "T8"}, {tag = "t9", kind = "int", table = "T9"}, {tag = "t10", kind = "int", table = "T10"}, {tag = "t11", kind = "int", table = "T11"}, {tag = "t12", kind = "int", table = "T12"}, {tag = "t13", kind = "int", table = "T13"}, {tag = "t14", kind = "int", table = "T14"}, {tag = "t15", kind = "int", table = "T15"}, {tag = "t16", kind = "int", table = "T16"}})
local p = f.probe
return f.show{v = f.fact(p.tag, p.n).value}
