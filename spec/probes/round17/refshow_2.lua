tq.use("u16", {only = {"identifier"}})

local f = tq.use("probe_u16").build({{tag = "t1", kind = "int", table = "T1"}, {tag = "t2", kind = "int", table = "T2"}, })
local p = f.probe
return f.show{t = f.fact(p.tag, p.n), u = f.fact(p.tag, p.n), w = f.fact(p.tag, p.n).value}
