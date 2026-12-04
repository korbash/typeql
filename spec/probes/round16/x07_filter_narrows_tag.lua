
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}})
local p = f.probe
local rows = f.Probe:filter(p.tag:eq("i"))
return f.show({v = f.fact(p.tag, p.n).value}, rows)
