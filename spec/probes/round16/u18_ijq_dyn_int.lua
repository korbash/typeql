
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}, {tag = "q", kind = "pairi", table = "T_PAIRI"}})
local p = f.probe
return f.show{v = f.fact(p.tag, f.key("int")).value}
