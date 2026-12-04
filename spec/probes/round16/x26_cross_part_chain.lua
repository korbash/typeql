
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}})
local p = f.probe
local x1 = f.fact("i", p.n)
return f.show{v = f.fact("j", x1.value - 100).value}
