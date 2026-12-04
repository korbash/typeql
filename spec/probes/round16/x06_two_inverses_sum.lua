
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}})
local p = f.probe
return f.show{v = f.fact("i", p.n).value + f.fact("j", p.n).value}
