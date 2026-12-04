
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}})
local p = f.probe
local x1 = f.fact(p.tag, p.n)
local x2 = f.fact("i", p.n)
return f.show{e = x1:eq(x2), ev = x1.value:eq(x2.value)}
