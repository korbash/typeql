
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local p = f.probe
local x = f.fact("p", f.key("pair"))
return f.show({v = x.value}, f.Probe:filter(x.value:gt(400)))
