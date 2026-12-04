
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}, {tag = "s", kind = "str", table = "T_STR"}, {tag = "d", kind = "deep", table = "T_DEEP"}})
local p = f.probe
return f.show{v = f.fact(p.tag, f.key("str")).value}
