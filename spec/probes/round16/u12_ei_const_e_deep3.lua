
local f = tq.use("probe_u16").build({{tag = "e", kind = "deep3", table = "T_DEEP3"}, {tag = "i", kind = "int", table = "T_INT"}})
local p = f.probe
return f.show{v = f.fact("e", f.key("deep3")).value}
