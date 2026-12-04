
local f = tq.use("probe_u16").build({{tags = {"i", "j"}, kind = "int", table = "T_IJ"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local p = f.probe
return f.show{v = f.fact(p.tag, f.key("int")).value}
